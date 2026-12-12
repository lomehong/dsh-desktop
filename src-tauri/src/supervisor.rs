//! 子进程监督：spawn（随机端口 + stdout URL 解析）、守护重启、整树击杀。
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::runtime::{self, Launch};
use crate::{install, status, webview, AppState};
use tauri::Manager;

/// 等待 stdout 出现 URL 行的时限（全新 DSH_HOME 首启要装 profile 依赖，给足时间）。
const URL_WAIT_SECS: u64 = 180;
/// URL 出现后等待 HTTP 就绪的时限。
const HEALTH_WAIT_SECS: u64 = 60;
/// 服务异常退出后的自动重启上限（一次会话内）。
pub const MAX_AUTO_RESTARTS: u32 = 3;

/// 流程闸锁（0.1.28 起排队语义）：一条流程（收尾/翻转/探活/启动）从头到尾独占
/// 一把闸锁；其他流程 acquire 时**排队等待**而非静默放弃——旧版「见置位即整段
/// 静默返回」会丢并发请求，用户视角是「点了没反应」（守护线程在流程在途时检测到
/// 子进程退出、随后 start_service 静默 no-op，服务甚至不会重启）。
///
/// 不变式（延续 0.1.17）：一条流程只取放闸锁各一次，中途不释放——否则托盘断开等
/// 并发流程可在流程中途插入 stop/mode 翻转，造成 mode/origin/UI 短暂分叉。锁内
/// 主体一律以 `_locked` 后缀命名，禁止再取本锁。模式读取也移入锁内（restart_by_mode：
/// 排队等到的时点模式可能已被前一流程翻转，锁外读是脏读）。
///
/// 死锁面评估：acquire 阻塞时不持任何其他锁；持闸锁期间调用的 tray::rebuild/status/
/// webview 均在主线程派发且主线程从不取本锁（所有触达本锁的命令/托盘路径都先另起
/// 线程）；watch_child 每 3s tick 见置位即跳过（探测语义不变，守护在流程期间暂停）；
/// 其余 child/proxy 锁的获取顺序恒为 restarting → child/proxy，无环。流程主体内
/// 全部等待有界（URL 180s + HTTP 60s），排队者不会无限饥饿。
pub struct FlowGate {
    held: Mutex<bool>,
    idle: Condvar,
}

impl FlowGate {
    pub const fn new() -> Self {
        Self {
            held: Mutex::new(false),
            idle: Condvar::new(),
        }
    }

    /// 阻塞直到取得闸锁。调用方都在专用线程上（命令层/托盘/守护各自 spawn），
    /// 排队等待不卡主线程；在途流程结束后本流程才整段执行。
    pub fn acquire(&self) {
        let mut held = self.held.lock().unwrap();
        while *held {
            held = self.idle.wait(held).unwrap();
        }
        *held = true;
    }

    /// 释放闸锁并唤醒全部排队者（被唤醒者竞争 Mutex，天然串行取锁）。
    pub fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.idle.notify_all();
    }

    /// 探测（不排队）：仅守护线程 tick 用——流程在途期间跳过检查即可，
    /// 检测到退出后的重启意图走 start_service 的排队 acquire，不会丢。
    pub fn is_held(&self) -> bool {
        *self.held.lock().unwrap()
    }
}

/// 一个已拉起的 dsh web 服务：子进程句柄 + 实际监听地址（随机端口）。
pub struct Running {
    pub child: Child,
    /// 服务 origin（http://127.0.0.1:<port>）：导航放行、事件流订阅、pid 登记用。
    pub base_url: String,
    /// dsh 报告的启动 URL。v0.1.2 起带一次性 token（`/?token=…`），旧版与
    /// base_url 等价——就绪探测与 webview 首航必须走它：无 token 的 GET /
    /// 在 v0.1.2+ 是 401，token 交换（303 + Set-Cookie）才是进入主界面的正门。
    pub launch_url: String,
    /// 启动期输出尾环（spawn_dsh 读线程持续写入，读端只读）：URL 解析成功后
    /// 进程仍可能卡在 HTTP 就绪前（如 profile 依赖安装失败循环报错），
    /// start_service_locked 的「服务未就绪」错误据此附带最近输出。
    pub startup_tail: Arc<Mutex<VecDeque<String>>>,
}

/// URL 等待循环从读线程收到的信号：找到了监听地址，或读到了致命崩溃特征。
#[derive(Debug, PartialEq)]
enum SpawnSignal {
    Ready(String, String),
    /// stderr 命中崩溃特征（Node.js 崩溃横幅）；附错误首行供加载页直接展示。
    Crashed(String),
}

/// 从一行 stdout 解析 `dsh web: <url>[ (LAN: <url>)]`，返回 (origin, 启动 URL)。
/// v0.1.2 起 URL 携带一次性 token，必须原样保留；只认 loopback 地址，
/// LAN 候选（括号内）一律忽略。解析不出 loopback 地址的行直接跳过，
/// 继续等下一行（如 `--no-open` 提示行）。
fn parse_web_url(line: &str) -> Option<(String, String)> {
    let marker = "dsh web: ";
    let idx = line.find(marker)?;
    let url = line[idx + marker.len()..].split_whitespace().next()?;
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    Some((format!("http://127.0.0.1:{digits}"), url.to_string()))
}

/// 就绪地址一致性（纯函数便于单测）：同一世代内首次解析出的 (origin, url) 是唯一
/// 事实；后续行再解析出不同地址视为冲突——真服务不会中途改端口重报就绪行，冲突
/// 输出不可信（对齐 studio host-supervisor 的 conflicting readiness URL 防御）。
/// 首次命中返回 Ok(Some)；重复同一地址返回 Ok(None)；冲突返回 Err 并保留首次。
fn accept_ready(
    seen: &mut Option<(String, String)>,
    line: &str,
) -> Result<Option<(String, String)>, String> {
    let Some(parsed) = parse_web_url(line) else {
        return Ok(None);
    };
    match seen {
        None => {
            *seen = Some(parsed.clone());
            Ok(Some(parsed))
        }
        Some(prev) if *prev == parsed => Ok(None),
        Some(_) => Err(format!(
            "服务报告了冲突的监听地址 {}（以首次 {} 为准）",
            parsed.0,
            seen.as_ref().unwrap().0
        )),
    }
}

/// 启动期输出尾环容量（行数）：失败时随错误信息附上，加载页错误态直接可读，
/// 不必翻几百行日志。
const TAIL_LINES: usize = 40;
/// 尾部摘要单条上限（字符）：防极端长行撑爆加载页错误态。
const TAIL_MAX_CHARS: usize = 2048;

/// 启动期输出尾部环形缓冲（纯函数便于单测）：超容量丢最旧行。
fn push_tail(tail: &mut VecDeque<String>, line: &str) {
    if tail.len() == TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line.to_string());
}

/// 尾环格式化为可读摘要（纯函数）：按字符截断（字节切片会切进多字节 UTF-8 中间），
/// 空尾环返回空串，由调用方决定是否拼接。
fn tail_text(tail: &VecDeque<String>) -> String {
    let joined = tail
        .iter()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    let total = joined.chars().count();
    if total > TAIL_MAX_CHARS {
        format!("…{}", joined.chars().skip(total - TAIL_MAX_CHARS).collect::<String>())
    } else {
        joined
    }
}

/// 失败信息拼尾部摘要（纯函数）：空摘要原样返回，不产生空段落。
fn with_tail(msg: &str, tail: &str) -> String {
    if tail.is_empty() {
        return msg.to_string();
    }
    format!("{msg}\n最近输出：\n{tail}")
}

/// 识别 Node.js 致命错误横幅（纯函数便于单测）。崩溃 stderr 以
/// `Node.js v<semver>` 整行收尾（行首 `[err] ` 前缀容忍）；错误信息中途出现
/// 「Node.js」字样不算。摘要把手在 stderr 读线程：横幅前最近一条 `Error:` 行。
/// guardian 的运行期规则表复用同一判定（pub(crate)）。
pub(crate) fn crash_banner(line: &str) -> Option<String> {
    let t = line.trim_start_matches("[err] ").trim();
    if t.starts_with("Node.js v") && t["Node.js v".len()..].starts_with(|c: char| c.is_ascii_digit()) {
        Some(t.to_string())
    } else {
        None
    }
}

/// 识别「本地链接插件缺依赖」崩溃并生成可操作提示（纯函数便于单测）。
/// cordis-plugin-loader 对 link: 到 profile 之外的插件不做裸导入重映射，按插件
/// 真实路径解析依赖——dev 仓库没装依赖就 ERR_MODULE_NOT_FOUND（真实故障：digital-twin
/// 套件 link: 安装后 Cannot find package '@deepseek-ai/schemastery'）。提示直接给出
/// 修复动作，错误页不再只有堆栈。guardian 运行期规则表复用同一判定（pub(crate)）。
pub(crate) fn local_plugin_hint(line: &str) -> Option<String> {
    const PKG_MARK: &str = "Cannot find package '";
    const FROM_MARK: &str = "imported from ";
    let pkg_i = line.find(PKG_MARK)? + PKG_MARK.len();
    let pkg: String = line[pkg_i..].chars().take_while(|c| *c != '\'').collect();
    let from_i = line.find(FROM_MARK)? + FROM_MARK.len();
    let from = line[from_i..].trim();
    if pkg.is_empty() || from.is_empty() {
        return None;
    }
    Some(format!(
        "（本地链接插件缺依赖 {pkg}：在插件源码目录或其仓库根安装依赖后重启，例如 cd 所在仓库执行 pnpm install；插件源码位于 {from}）"
    ))
}

/// 崩溃/退出错误串是否为「profile bundle 无法解析」特征（dsh loadProfile 对失联
/// bundle 硬失败，真实故障：迁移后 dsh-better-sidebar 启动即崩）。匹配整个错误串
/// 而非单行：失败路径会把启动尾环（含原始 Error 行）拼进错误信息。
fn is_profile_bundle_error(msg: &str) -> bool {
    msg.contains("cannot resolve profile bundle")
}

/// 从 bundle 解析错误串提取受影响 profile 名（纯函数便于单测）。优先取错误自带
/// 修复提示 `dsh plugin --profile <name> install` 中的名字，退回 `profiles<sep><name>`
/// 路径段（Windows `\`、Unix `/` 都认）；定位失败返回 None，调用方兜底全量补装。
fn profiles_from_bundle_error(msg: &str) -> Option<Vec<String>> {
    let token_after = |prefix: &str, from: usize| -> Option<String> {
        let rest = msg.get(from + prefix.len()..)?;
        let token: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        (!token.is_empty()).then_some(token)
    };
    // 1) 修复提示：`--profile <name>`（名字在提示里裸出现，无引号）
    let mut search = 0;
    while let Some(rel) = msg[search..].find("--profile ") {
        let abs = search + rel;
        if let Some(name) = token_after("--profile ", abs) {
            return Some(vec![name]);
        }
        search = abs + "--profile ".len();
    }
    // 2) 路径段：profiles\<name> / profiles/<name>
    let mut search = 0;
    while let Some(rel) = msg[search..].find("profiles") {
        let abs = search + rel;
        let rest = &msg[abs + "profiles".len()..];
        let mut chars = rest.chars();
        if matches!(chars.next(), Some('\\') | Some('/')) {
            let token: String = chars
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if !token.is_empty() {
                return Some(vec![token]);
            }
        }
        search = abs + "profiles".len();
    }
    None
}

/// 进程登记（JSON）：壳 pid + dsh 子进程 pid + 实际端口。
#[derive(serde::Serialize, serde::Deserialize)]
struct PidRecord {
    shell_pid: u32,
    child_pid: u32,
    port: u16,
}

/// pid 记录 JSON（纯函数便于单测）：port 未知时以 0 占位——记录仅用于孤儿识别，
/// cleanup_stale_orphan 只读 pid 字段，端口缺失无碍。
fn pid_record_json(child_pid: u32, port: u16) -> Option<String> {
    let rec = PidRecord {
        shell_pid: std::process::id(),
        child_pid,
        port,
    };
    serde_json::to_string_pretty(&rec).ok()
}

/// 进程登记落盘，供下次启动识别孤儿。冷启动路径会调用两次：
/// spawn 成功即刻（端口 0 占位）与 URL 解析成功后（真实端口覆盖）。
fn write_pid_record(child_pid: u32, port: u16) {
    if let Some(json) = pid_record_json(child_pid, port) {
        let path = runtime::pid_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

/// 从服务 origin 取端口（纯函数；解析不出按 0 占位，与 pid 记录占位语义一致）。
fn base_url_port(base_url: &str) -> u16 {
    base_url
        .rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0)
}

/// 启动时清理「壳被强杀后残留的孤儿 dsh 进程树」。两层：
/// ① 特征清扫：cmdline 含本应用独占数据目录（dsh-desktop-app-data）的 node.exe
///    一律击杀——pid 登记只记最后一个 child，guardian 多轮重启漏杀的孤儿不在册
///    （2026-11-17 实机曾积 13 个锁死 node 目录 → 自愈 rename 报
///    ERROR_DIR_NOT_EMPTY「目录不是空的」，自愈永远失败）。⚠ 签名必须钉死
///    本应用独占路径：本机还有其他项目也跑 dsh 运行时（不同根路径，如安装
///    目录下的遗留 node），宽匹配 `@deepseek-ai\dsh\bin.js` 会误杀邻居服务。
/// ② 登记在册的单棵孤儿树整树击杀（pid 复用防御保留：进程名须在 dsh 启动链）。
/// 壳 pid 仍存活说明是并行实例（单实例插件之外的兜底），两层都不动。
pub fn cleanup_stale_orphan() {
    let recorded = std::fs::read_to_string(runtime::pid_file())
        .ok()
        .and_then(|text| serde_json::from_str::<PidRecord>(&text).ok());
    let _ = std::fs::remove_file(runtime::pid_file());
    if recorded.as_ref().is_some_and(|rec| runtime::process_alive(rec.shell_pid)) {
        // 另一个壳实例仍在运行（其子进程归它管）
        return;
    }
    sweep_orphan_dsh_processes();
    let Some(rec) = recorded else {
        return; // 无登记（首次启动等）：①已兜住
    };
    let Some(name) = runtime::process_name(rec.child_pid) else {
        return; // 子进程已不在
    };
    let launcher_chain = ["node.exe", "cmd.exe", "node", "sh"];
    if !launcher_chain.contains(&name.as_str()) {
        return; // pid 被复用成了无关进程，不动
    }
    if let Some(mut log) = runtime::open_log_append() {
        let _ = writeln!(log, "[清理] 击杀上次强杀残留的孤儿进程树 pid={} name={}", rec.child_pid, name);
    }
    kill_tree(rec.child_pid);
}

/// ① 的执行体（Windows 专用；unix 启动链用进程组 KILL，漏网面小，暂不加扫）。
/// 用 PowerShell Get-CimInstance 按命令行特征找本应用运行时的 node 进程并整批
/// 击杀（系统自带零新依赖；启动线程异步执行，WMI 查询秒级不卡窗口）。命中
/// pid 写回日志留证。查询失败不影响启动（还有 ② 与自愈重试兜底）。
#[cfg(windows)]
fn sweep_orphan_dsh_processes() {
    const SIGNATURE: &str = "*dsh-desktop-app-data*";
    let script = "Get-CimInstance Win32_Process -Filter \"Name='node.exe'\" | \
Where-Object { $_.CommandLine -like '*dsh-desktop-app-data*' } | \
ForEach-Object { Write-Output $_.ProcessId; Stop-Process -Id $_.ProcessId -Force }";
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    runtime::no_window(&mut cmd);
    match cmd.output() {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => {
            let pids = String::from_utf8_lossy(&o.stdout);
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[清理] 特征清扫孤儿 dsh 进程（cmdline 含 {}）: {}",
                    SIGNATURE, pids.trim());
            }
        }
        Ok(_) => {}
        Err(_) => {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[清理] 孤儿进程特征清扫执行失败（不影响启动，自愈重试兜底）");
            }
        }
    }
}

#[cfg(not(windows))]
fn sweep_orphan_dsh_processes() {}

/// 杀掉整个进程树（dsh 会派生工作线程/子进程，必须整树清理）。
pub fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        let _ = runtime::no_window(&mut cmd).status();
    }
    #[cfg(unix)]
    {
        // spawn 时启用了独立进程组（pgid == pid），负号表示整组信号
        let _ = Command::new("kill").args(["-TERM", &format!("-{pid}")]).status();
        std::thread::sleep(Duration::from_millis(1500));
        let _ = Command::new("kill").args(["-KILL", &format!("-{pid}")]).status();
    }
}

/* ── 任务感知退出（对照官方 desktop 的 quit-inspection 设计） ── */

/// 事件流订阅线程随帧刷新会话活跃状态（AppState.tasks_running/last_task_active_ms）。
/// running 表由 handle_remote_frame 维护（turn/start 与 api-session/status 真 values）。
pub fn note_session_activity(app: &tauri::AppHandle, running: &std::collections::HashMap<String, bool>) {
    use std::sync::atomic::Ordering;
    let any = running.values().any(|r| *r);
    let state = app.state::<crate::AppState>();
    state.tasks_running.store(any, Ordering::Relaxed);
    if any {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        state.last_task_active_ms.store(now, Ordering::Relaxed);
    }
}

/// 「可能有未完成任务」判定（对照官方 desktop quit-inspection 的两项事实）：
/// 服务存活且满足任一：
/// 1. 任一会话在跑（`api-session/status` 的 running 真值，含子代理回合）；
/// 2. 有审批/提问在等用户决定（waterfall 未应答）——Agent 卡在那里等，退出即丢；
/// 3. 2 分钟内有活跃回合（刚落幕的回合可能还有收尾动作）。
/// 事件流未连接（last=0 且无 pending）时不误报。
pub fn tasks_likely_active(app: &tauri::AppHandle) -> bool {
    use std::sync::atomic::Ordering;
    let state = app.state::<crate::AppState>();
    if state.child.lock().unwrap().is_none() {
        return false; // 服务未运行：无任务可言
    }
    if state.tasks_running.load(Ordering::Relaxed) {
        return true;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let recent = |ms: u64| ms != 0 && now.saturating_sub(ms) < 120_000;
    // 刚出现审批/提问：Agent 正在等用户决定，退出即丢
    if recent(state.last_approval_ms.load(Ordering::Relaxed)) {
        return true;
    }
    // 刚有活跃回合：可能还有收尾动作
    recent(state.last_task_active_ms.load(Ordering::Relaxed))
}

/// 退出/重启/更新前的统一守卫（对照官方规则，三条都实现了）：
/// - 系统正在关机/注销/重启 → **跳过**确认（不能拖住系统关机）；
/// - 已有确认框打开 → **并入**：直接返回 false（本次请求不再叠框、也不执行）；
/// - 无任务或无服务 → 直接放行；
/// - 否则弹阻塞确认框。返回 true = 允许继续。
/// 必须在非主线程调用（tray/菜单/更新流程都已在线程内）。
pub fn confirm_before_interrupt(app: &tauri::AppHandle, body: &str) -> bool {
    use std::sync::atomic::Ordering;
    let state = app.state::<crate::AppState>();
    if !tasks_likely_active(app) {
        return true;
    }
    // 已有框在开：官方语义是「并入已有对话框」，即本次请求放弃、不重复弹框。
    // 此前静默 false——调用方（升级/更新）只闪一句状态文字，日志零痕迹，
    // 2026-11-30 实机排查升级故障时此分支完全不可见，至少落日志留证
    if state
        .quit_prompt_open
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        if let Some(mut log) = runtime::open_log_append() {
            use std::io::Write;
            let _ = writeln!(log, "[确认] 有确认框占线，本次请求放弃（不执行、不弹框）");
        }
        return false;
    }
    let allowed = confirm_interrupt(app, body);
    state.quit_prompt_open.store(false, Ordering::SeqCst);
    if let Some(mut log) = runtime::open_log_append() {
        use std::io::Write;
        let _ = writeln!(log, "[确认] 任务确认框结果：{}", if allowed { "继续" } else { "取消" });
    }
    allowed
}

/// 审批/提问事件的时间戳（events 订阅线程调用）：壳只把 waterfall 放行给页面，
/// 并不知道页面是否已处理；所以按「最近 N 秒内出现过审批请求」判定，
/// 而不是维护精确的在途计数（壳从来没有这个事实）。
pub fn note_approval_seen(app: &tauri::AppHandle) {
    use std::sync::atomic::Ordering;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    app.state::<crate::AppState>()
        .last_approval_ms
        .store(now, Ordering::Relaxed);
}

/// 阻塞确认框（须在非主线程调用）。true = 用户确认继续。
/// 带自动超时：系统关机/注销时 Windows 只会给我们几秒，无限等待的对话框会
/// 拖住关机（甚至被系统判为「阻止关机」）。超时按「继续」处理——关机语义就是
/// 用户已经决定离开，没必要也不应该拦。日常退出时 30 秒足够用户读完再决定。
pub fn confirm_interrupt(app: &tauri::AppHandle, body: &str) -> bool {
    use tauri_plugin_dialog::DialogExt;
    // 克隆句柄给新线程：dialog() 借用 app，直接 move 会逃逸出函数生命周期
    let app = app.clone();
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    // 对话框本身没有超时 API：放到另一条线程等它的结果，本线程按超时收口。
    let body = body.to_string();
    std::thread::spawn(move || {
        let answer = app
            .dialog()
            .message(&body)
            .title("DSH Desktop")
            .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancelCustom(
                "继续".into(),
                "取消".into(),
            ))
            .blocking_show();
        let _ = tx.send(answer);
    });
    match rx.recv_timeout(CONFIRM_TIMEOUT) {
        Ok(answer) => answer,
        // 超时（多半是系统关机在催）：按继续处理，不拖住系统
        Err(_) => true,
    }
}

/// 退出确认框的超时上限。取 30 秒：足够日常阅读决定；系统关机时 Windows 会先行
/// 终止进程，这里的超时只是兜底，避免我们成为关机的阻塞者。
const CONFIRM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 拉起 `dsh web --no-open --port 0`：随机端口由 OS 分配，实际地址从 stdout 的 URL 行解析；
/// 全部输出同步 tee 到日志文件。未能在时限内解析出 URL 视为启动失败。
/// 0.1.17 冷启动孤儿缺口修复：spawn 成功即刻 ①写 pid 记录（端口未知 0 占位）
/// ②child 挂入 AppState.child——此前 URL 等待窗口（最长 URL_WAIT_SECS）内两者皆空，
/// 壳退出（RunEvent::Exit）或被强杀会让 dsh 进程树孤儿化，且下次启动无据可查。
/// 需要 app 以访问 AppState；失败路径统一「从 state 槽位取句柄再收尸」：
/// 槽位空 = 已被退出路径收走，天然防双杀（世代内 watch_child 因 restarting 置位
/// 不会触碰槽位，见 start_service 的闸锁注释）。
pub fn spawn_dsh(app: &tauri::AppHandle, launch: Launch) -> Result<Running, String> {
    let log = runtime::open_log_append().ok_or_else(|| "无法写入日志文件".to_string())?;
    let log = Arc::new(Mutex::new(log));
    // 服务端口决策（settings.html 配置，launcher.json 持久化）：默认随机（--port 0，
    // OS 分配零冲突）；配置了固定端口且空闲则用之，被占自动回退随机并留证——
    // 绝不因端口冲突起不来。实际监听地址仍以 stdout 报告为准（parse_web_url）。
    let spawn_port = {
        let fixed = crate::settings::fixed_port();
        let busy = fixed.is_some() && !crate::settings::port_free(fixed.unwrap());
        let chosen = crate::settings::decide_spawn_port(fixed, busy);
        if chosen != 0 {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[端口] 使用固定端口 {chosen}（launcher.json）");
            }
        } else if let Some(p) = fixed {
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[端口] 固定端口 {p} 被占用，本次回退随机端口");
            }
        }
        chosen
    };
    let mut cmd = match launch {
        Launch::Portable => {
            let node = runtime::node_exe();
            let bin = runtime::dsh_bin_js();
            if !node.exists() || !bin.exists() {
                return Err("便携运行时就绪检查失败，请重新安装运行环境。".into());
            }
            let node_dir = node.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let sep = if cfg!(windows) { ";" } else { ":" };
            let sys = std::env::var("PATH").unwrap_or_default();
            let mut c = Command::new(&node);
            // webview 的 127.0.0.1 cookie jar 会随每次核心重启积累一枚 dsh-auth-*
            // （cookie 名按 authority 哈希、域名同为 127.0.0.1，端口不参与隔离），
            // Cookie 头超过 Node 默认 16KB 上限后请求一律 431。整包请求（/plugins/?…，
            // 请求行最长）最先撞线——真实故障 2026-09-10：UI 永远卡「Failed to load
            // plugins」，curl/独立浏览器均正常。放宽到 128KB 作结构性兜底。
            c.arg("--max-http-header-size=131072");
            // 诊断探针（默认关闭）：DSH_DESKTOP_INSPECT=1 时给服务进程开 9236
            // 调试端口，供外部抓取挂死进程的 JS 调用栈（2026-11-05 服务挂死排查）。
            // 注意：从开始菜单启动的壳不会继承 setx 后的环境变量（explorer 环境快照
            // 不刷新），需从新开终端启动或重启电脑后才生效。
            if std::env::var("DSH_DESKTOP_INSPECT").as_deref() == Ok("1") {
                c.arg("--inspect=9236");
            }
            c.arg(&bin).arg("web");
            // 容错：镜像旧包可能缺 --no-open，按实际能力决定是否传，避免「unknown option」崩溃
            if install::web_supports_no_open() {
                c.arg("--no-open");
            }
            c.args(["--port", &spawn_port.to_string()])
                .env("PATH", format!("{}{}{}", node_dir.display(), sep, sys))
                .current_dir(node_dir);
            // dsh-desktop 专属 DSH home（便携=包内 home，安装版=数据目录 home）：
            // 与系统 dsh/persona 的 ~/.dsh 隔离，杜绝多版本交叉污染 profile 插件树。
            let home = runtime::app_home();
            c.env("DSH_HOME", &home);
            c.env("npm_config_cache", home.join(".npm-cache"));
            // macOS .app bundle 环境缺少 HOME / NODE_PATH，Node.js ESM 模块解析依赖它们
            #[cfg(not(windows))]
            {
                let home = std::env::var("HOME").unwrap_or_default();
                let nm = runtime::runtime_root().join("node").join("lib").join("node_modules");
                let dsh_nm = nm.join("@deepseek-ai").join("dsh").join("node_modules");
                c.env("HOME", home)
                    .env("NODE_PATH", format!("{}:{}", nm.display(), dsh_nm.display()));
            }
            c
        }
    };
    // 多 Agent 设备消毒：opencode 安装器会把 opencode 的御符 agent token 写进
    // 用户级环境变量 YUYI_TOKEN（HKCU\Environment）。凭证服务（dsh-credentials-local）
    // 的解析层序里「继承的进程环境」优先级最高、压过 $DSH_HOME/.credentials.yaml，
    // dsh 子进程一旦继承就会被 dsh-yuyi 等插件借 opencode 身份连 hub（hub 侧身份
    // 错配、吊销联动失效）。dsh 适配器 token 的正确来源是 dsh 凭证库（设置 UI 录入）
    // 或 ~/.yuyi/dsh-token（Yuyi 安装器 dsh 分支写入），绝不继承用户级 YUYI_TOKEN。
    // YUYI_HUB / YUYI_DEVICE / YUYI_YUFU_URL 是设备级公共配置（安装器语义），保留继承。
    runtime::configure_command(&mut cmd)?;
    cmd.env_remove("YUYI_TOKEN");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // macOS/Linux：独立进程组，整组终止不波及父进程（App）
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = runtime::no_window(&mut cmd).spawn().map_err(|e| format!("启动 dsh web 失败: {e}"))?;
    // 进程树保底（2026-11 孤儿事故的结构性修复）：立即把 dsh 纳入壳持有的
    // kill-on-close 作业——壳消失（正常退出/崩溃/被安装器强杀）时内核连带收走
    // 整棵树，不再依赖事后清扫。加入动作必须紧跟 spawn（窗口期越短越好）。
    crate::job::adopt(child.id());

    let stdout = child.stdout.take().ok_or("无法捕获 dsh 输出")?;
    let stderr = child.stderr.take().ok_or("无法捕获 dsh 错误输出")?;

    // 早期登记（时机是本修复的关键：先于可能长达 URL_WAIT_SECS 的 URL 等待）。
    // 此后直到成功返回，child 句柄的唯一事实来源是 state 槽位。
    write_pid_record(child.id() as u32, 0);
    let state: tauri::State<AppState> = app.state();
    *state.child.lock().unwrap() = Some(child);

    let (tx, rx) = std::sync::mpsc::channel::<SpawnSignal>();
    // 启动期输出尾环：stdout/stderr 双线程写入，失败路径读取附进错误信息（诊断留证）
    let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let log_out = Arc::clone(&log);
    let tx_out = tx.clone();
    // 原始 tx 立即丢弃：发送端只剩两个读线程各自的 clone——stdout/stderr 双双 EOF
    // （进程退出）时通道断开，下方 recv_timeout 的 Disconnected 分支才可达。
    // 否则崩溃场景永远白等满 URL_WAIT_SECS（0.1.18 真实故障：node 崩溃后壳仍报
    // 「180 秒未报告监听地址」而非「服务提前退出」）。
    let tx_err = tx.clone();
    drop(tx);
    let tail_out = Arc::clone(&tail);
    // 最近一次子进程输出时刻：等待循环据此发现「进程活着但零输出」（2026-11-05
    // 真实故障：服务进程被环境问题挂成零输出静默，此前壳只会在 180 秒后给出
    // 无指向性的「未报告监听地址」，用户面对的是无解释的转圈）
    let last_output = Arc::new(Mutex::new(std::time::Instant::now()));
    let last_out_wait = Arc::clone(&last_output);
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        // 同世代就绪地址唯一事实：首次解析结果定格，冲突行忽略并留证日志
        let mut seen: Option<(String, String)> = None;
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if let Ok(mut t) = last_out_wait.lock() {
                *t = std::time::Instant::now();
            }
            if let Ok(mut f) = log_out.lock() {
                let _ = writeln!(f, "[out] {line}");
            }
            if let Ok(mut t) = tail_out.lock() {
                push_tail(&mut t, &line);
            }
            match accept_ready(&mut seen, &line) {
                Ok(Some((origin, url))) => {
                    let _ = tx_out.send(SpawnSignal::Ready(origin, url));
                }
                Ok(None) => {}
                Err(conflict) => {
                    if let Ok(mut f) = log_out.lock() {
                        let _ = writeln!(f, "[warn] {conflict}");
                    }
                }
            }
        }
    });
    // stderr 读线程：整行 tee 进日志之外，识别 Node.js 崩溃横幅（fatal stack 的
    // 收尾行），并把横幅前最近一条 `Error:` 行记作摘要随信号发出——加载页错误
    // 态直接可读，无须用户翻几百行日志（典型：插件 API 不匹配导致启动即崩）。
    let log_err = Arc::clone(&log);
    let tail_err = Arc::clone(&tail);
    std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        let mut last_error_line: Option<String> = None;
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if let Ok(mut f) = log_err.lock() {
                let _ = writeln!(f, "[err] {line}");
            }
            if let Ok(mut t) = tail_err.lock() {
                push_tail(&mut t, &line);
            }
            let stripped = line.trim_start_matches("[err] ").trim();
            if stripped.starts_with("Error:") || stripped.starts_with("AggregateError:") {
                let mut summary = stripped.to_string();
                if let Some(hint) = local_plugin_hint(stripped) {
                    summary.push_str(&hint);
                }
                last_error_line = Some(summary);
            }
            if let Some(banner) = crash_banner(&line) {
                let _ = tx_err.send(SpawnSignal::Crashed(match &last_error_line {
                    Some(e) => format!("{e}（{banner}）"),
                    None => banner,
                }));
                break; // 崩溃已确认：等待循环随即收尸，读线程无须继续
            }
        }
        drop(tx_err); // stderr EOF：进程退出，解除 URL 等待（崩溃快速失败路径之一）
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(URL_WAIT_SECS);
    let mut crash_detail: Option<String> = None;
    let mut zero_out_warned = false;
    let (base_url, launch_url) = loop {
        if std::time::Instant::now() > deadline {
            // 经槽位取句柄再整树击杀：槽位空 = 退出流程（RunEvent::Exit）已收尸，防双杀
            if let Some(mut child) = state.child.lock().unwrap().take() {
                kill_tree(child.id() as u32);
                let _ = child.wait();
            }
            let tail = tail.lock().map(|t| tail_text(&t)).unwrap_or_default();
            return Err(with_tail(
                &format!(
                    "服务在 {URL_WAIT_SECS} 秒内未报告监听地址（若期间无任何输出，多为服务启动时写文件被拒或 profile 数据异常——可先尝试以管理员身份运行应用；仍不行则将整个 home 目录改名后重启应用以重建）。请查看日志: {}",
                    runtime::log_file().display()
                ),
                &tail,
            ));
        }
        // 零输出早告警（一次性）：进程活着但长时间无一字输出——本次形态的
        // 早期信号。只改状态文字与日志，不打断等待（超长安装过程属正常）。
        if !zero_out_warned {
            let silent = last_output.lock().map(|t| t.elapsed()).unwrap_or_default();
            if silent >= Duration::from_secs(30) {
                zero_out_warned = true;
                if let Some(mut f) = runtime::open_log_append() {
                    let _ = writeln!(
                        f,
                        "[warn] 服务进程已 30 秒无任何输出（进程在但静默）。常见于服务启动时写文件迟迟未完成，或 profile 插件超长安装——继续观察"
                    );
                }
                status::set(app, "服务进程暂无输出（若长时间无进展，详见日志）…");
            }
        }
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(SpawnSignal::Ready(origin, url)) => break (origin, url),
            Ok(SpawnSignal::Crashed(detail)) => {
                crash_detail = Some(detail);
                // 不立即失败：给 URL 一线机会（横幅偶尔与就绪日志交错时避免误报，
                // e.g. 子线程崩了主进程仍在）。下一轮 recv_timeout 继续等 URL。
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // 已见崩溃横幅且再无 URL 到来：按崩溃快速失败，附可读摘要
                if let Some(detail) = crash_detail.take() {
                    if let Some(mut child) = state.child.lock().unwrap().take() {
                        kill_tree(child.id() as u32);
                        let _ = child.wait();
                    }
                    return Err(format!("dsh 启动崩溃：{detail}。完整日志: {}", runtime::log_file().display()));
                }
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                // 输出流先于 URL 结束：进程已退出（同样经槽位取回再 wait 回收）
                if let Some(mut child) = state.child.lock().unwrap().take() {
                    let _ = child.wait();
                }
                let hint = crash_detail
                    .map(|d| format!("（{d}）"))
                    .unwrap_or_default();
                let tail = tail.lock().map(|t| tail_text(&t)).unwrap_or_default();
                return Err(with_tail(
                    &format!(
                        "服务提前退出，未报告监听地址{hint}。请查看日志: {}",
                        runtime::log_file().display()
                    ),
                    &tail,
                ));
            }
        }
    };
    // 成功：把句柄从槽位取回装进 Running（start_service 随即重新登记）。
    // 槽位空只可能是壳退出流程已收走句柄（watch_child 在流程在途期间不碰槽位），
    // 此时进程树归退出路径管，本次启动按失败收场。
    let Some(child) = state.child.lock().unwrap().take() else {
        return Err("服务启动被壳退出流程中断".into());
    };
    Ok(Running { child, base_url, launch_url, startup_tail: tail })
}

/// 每轮启动重新检查应用自带运行时；不完整时锁内自愈，再复检后启动。
fn resolve_launch(app: &tauri::AppHandle) -> Result<Launch, String> {
    let state: tauri::State<AppState> = app.state();
    // 每轮重新检查，不能让缓存掩盖运行时在安装/卸载后发生的变化。
    match runtime::bootstrap_runtime() {
        Ok(launch) => {
            // 运行时完好的常规启动也走这里：每轮启动服务前跑电脑操作自检（自愈路径由
            // install_runtime_inner 自己调）——把已切换 profile 的托管块对齐到当前写法 / 重指向
            // helper，用户在插件页改过的开关原样保留。只读覆盖层文件、已是现状就不写盘；
            // 有改动或需要用户知道的事才发一次应用通知。
            crate::cua_provider::refresh_and_notify(app);
            *state.launch.lock().unwrap() = Some(launch);
            Ok(launch)
        }
        Err(e) if e.starts_with(runtime::NEED_AUTO_REPAIR) => {
            // 自愈流程：自动安装便携运行时 + 修复插件符号链接
            status::set(app, "应用自带运行时不完整，正在自动修复…");
            if let Some(mut log) = runtime::open_log_append() {
                use std::io::Write;
                let _ = writeln!(log, "[自愈] 触发原因: {e}");
            }
            install::ensure_runtime_locked(app)?;
            let launch = runtime::bootstrap_runtime()?;
            *state.launch.lock().unwrap() = Some(launch);
            Ok(launch)
        }
        Err(e) => Err(e),
    }
}

/// `restarting` 闸锁已升级为排队语义的 FlowGate（见 FlowGate 文档）：acquire 阻塞
/// 排队，流程原子性不变式与死锁面评估移至该处。

/// 官方 Windows 后端的共享服务没起来的提示：每个进程只弹一次（同 refresh_managed_blocks）。
static CUA_SERVICE_NOTIFIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 完整启动序列（锁内主体，须持 `restarting` 闸锁调用）：自举 → spawn → URL 解析 →
/// HTTP 就绪 → 放行导航 → 进 Harness UI。
fn start_service_locked(app: &tauri::AppHandle) -> Result<(), String> {
    let state: tauri::State<AppState> = app.state();
    let launch = resolve_launch(app)?;
    // 官方 Windows 后端的共享桌面服务：本应用提权运行时由壳托管启动，且必须先于服务就位
    // ——官方启动器发现管道不在就会经 Explorer 拉一个未提权的，提权的 dsh 服务连不上它
    // （见 cua_shared_service 模块文档）。没起来只提示一次、不阻断服务启动。
    let notes = crate::cua_shared_service::sync();
    if !notes.is_empty() && !CUA_SERVICE_NOTIFIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        crate::notifications::present(app, "电脑操作", &notes.join("\n"));
    }
    // 运行时完整性校验（对照官方 desktop-runtime.json 的启动校验）：清单在
    // 安装完成时写入，这里比对关键文件的 size+sha256。**不阻断启动**——文件
    // 缺失本来就由 ready_root 拦住；这里的作用是给「装着装着被截断 / 杀毒软件
    // 隔离了某个 .js」这类故障留下可读证据，并触发一次运行时自愈。
    if launch == Launch::Portable {
        match crate::runtime_manifest::verify(&runtime::runtime_root()) {
            crate::runtime_manifest::Verdict::Mismatch(detail) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[warn] 运行时完整性与清单不符：{detail}（继续启动，必要时走自愈重装）");
                }
            }
            crate::runtime_manifest::Verdict::Ok(n) => {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[清单] 运行时完整性校验通过（{n} 项）");
                }
            }
            crate::runtime_manifest::Verdict::NoManifest => {}
        }
    }
    // 自带核心版本预检：运行时核心若为
    // 超出壳适配线（DSH_MAX_ADAPTED）的版本（如上游已发布 0.1.3+ 但壳尚未放行），
    // 插件 API 代际可能不匹配——与其让服务崩溃后报「180 秒未报告监听地址」，
    // 不如启动前给出可操作文案（0.1.18 真实故障复盘）。解析失败不拦截（宽容：
    // 版本串异常时照常尝试启动，崩了有崩溃摘要兜底）。
    if launch == Launch::Portable {
        if let Some(v) = install::installed_dsh_version() {
            if let Some(triple) = install::version_triple_public(&v) {
                let (max_major, max_minor, max_patch) = install::max_adapted();
                if triple > (max_major, max_minor, max_patch) {
                    let is_pre = v.contains("-alpha") || v.contains("-rc") || v.contains("-beta");
                    let tag = if is_pre { "预发布版" } else { "新版本" };
                    return Err(format!(
                        "运行时 dsh 核心为 v{v}（{tag}），超出当前应用适配线（≤{max_major}.{max_minor}.{max_patch}）。\
                         插件可能因 API 不匹配而启动失败。请升级 dsh-desktop 应用本体以适配此版本。"
                    ));
                }
            }
        }
        // 镜像完整性自愈：已装包若缺 --no-open（npmmirror 滞后旧 tarball），切官方源重装。
        // 重装后能力即恢复；若离线重装失败，spawn 侧容错会省略 --no-open 兜底不崩。
        if !install::web_supports_no_open() {
            status::set(app, "检测到运行时包不完整，切换官方源重装 DSH…");
            install::force_reinstall_official()?;
        }
        // 核心版本变化自愈：清空 profile 插件目录强制按新核心重装，防版本错位崩溃。
        // dsh 启动 loadProfile 只解析 profile bundle 不安装（真实故障：cannot resolve
        // profile bundle "dsh-better-sidebar" 启动即崩），清空后必须主动补装，
        // 不能等 dsh 自己处理。
        let change = install::refresh_profile_plugins_if_core_changed();
        if !change.cleared.is_empty() {
            // 官方插件随核心对齐（2026-12-06 真机：钉在旧核心版本上的官方插件被新核心的兼容性
            // 检查跳过，飞书渠道整个不加载，而壳只在日志里留了一行）：先对齐再补装，结果通知给用户
            if change.from != change.to {
                status::set(app, "正在把官方插件对齐到新的 DSH 版本…");
                let (aligned, failed) = install::align_official_plugins(&change.cleared, &change);
                if !aligned.is_empty() || !failed.is_empty() {
                    crate::notifications::present(app, "DSH 已更新：官方插件对齐", &install::align_notice(&change, &aligned, &failed));
                }
            }
            status::set(app, "正在安装 profile 插件（核心更新后重新解析扩展）…");
            // 失败不阻断启动：bundle 缺失时 spawn 崩溃会走下方响应式自愈再补一轮
            if let Err(e) = install::install_profile_plugins(&change.cleared, "核心更新") {
                if let Some(mut log) = runtime::open_log_append() {
                    let _ = writeln!(log, "[warn] profile 插件主动补装失败: {e}");
                }
                // 只写日志等于让用户自己发现某个插件不见了：通知里带上官方命令给的原因
                crate::notifications::present(app, "部分 profile 插件没有装上", &e);
            }
        }
    }
    // 凭证文件权限自愈（全模式）：dsh 0.1.3+ 的 credentials-local 在 POSIX 系统对
    // .credentials.yaml 强制 owner-only（组/他人可读即抛错），webserver 处理器抛错
    // 后 res.destroy() 掐断连接，WebKit 侧表现为 credentials/set "Load failed"
    // （Mac 实机故障：旧版 dsh/迁移拷贝留下 644 的凭证文件）。启动前归位为 600。
    install::enforce_credentials_owner_mode();
    // webserver keep-alive 补丁：keepAliveTimeout 5s→65s。Node 默认 5 秒关空闲连接，
    // WebKit 连接池保留更久且不自动重试 POST——停顿后首个请求撞陈旧连接即报
    // 「client api:... failed: Load failed」（Mac 实机：发消息/存凭证/加载预设多处偶发）。
    install::patch_webserver_keepalive();
    // spawn 前 profile 根配置写入探测（2026-11-05 真实故障：home/profiles/web/
    // cordis.yml 写入被系统级拦截（精确到单个文件），dsh compose 被拒后服务
    // 无声挂死（事件循环空等），UI 只有转圈且守护/超时都给不出指向。前置探测
    // 把这类环境问题前置成可读报错与修复指引；远程模式无本地 home，跳过。
    if launch == Launch::Portable {
        if let Err(e) = install::probe_profile_write() {
            crate::notifications::record(app, "服务启动被拦截", &e);
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(log, "[拦截] profile 写入预检失败: {e}");
            }
            status::fail(app, &e);
            return Err(e);
        }
    }
    status::set(app, "正在启动 DSH 服务…");
    // spawn_dsh 内部已把 child 挂入 state（冷启动孤儿修复）；此处拿回 Running 后
    // 用真实端口覆盖占位 pid 记录并重新登记句柄。
    // 响应式自愈：崩溃特征为 profile bundle 失联（profile 配置在场而插件实体缺失：
    // 外部带入的 home、上次安装被打断等）→ 补装后重试一次；仍失败则原样上报
    // （插件与核心 API 代际错位等无自动修法，错误页附带的崩溃摘要可读）。
    // 仅重试一次，配合外层守护重启上限有界。
    let running = match spawn_dsh(app, launch) {
        Ok(r) => r,
        Err(e) if is_profile_bundle_error(&e) => {
            let profiles = profiles_from_bundle_error(&e).unwrap_or_else(install::profile_names);
            status::set(app, "检测到 profile 插件缺失，正在自动修复后重启服务…");
            if let Some(mut log) = runtime::open_log_append() {
                let _ = writeln!(
                    log,
                    "[自愈] 启动崩溃为 profile bundle 失联，补装后重试: {}",
                    profiles.join(",")
                );
            }
            install::install_profile_plugins(&profiles, "启动自愈")
                .map_err(|e2| format!("{e}\n[自愈失败] {e2}"))?;
            spawn_dsh(app, launch)?
        }
        Err(e) => return Err(e),
    };
    *state.origin.lock().unwrap() = Some(running.base_url.clone());
    write_pid_record(running.child.id() as u32, base_url_port(&running.base_url));
    *state.child.lock().unwrap() = Some(running.child);
    status::set(app, "等待服务就绪（首次启动约需 10~60 秒）…");
    if !crate::readiness::wait_http_ok(&running.launch_url, Duration::from_secs(HEALTH_WAIT_SECS)) {
        // URL 已到但 HTTP 未就绪：服务多半卡在启动后半程（profile 依赖安装失败等），
        // 尾环里正是最近报错，附进错误信息免翻日志
        let tail = running.startup_tail.lock().map(|t| tail_text(&t)).unwrap_or_default();
        return Err(with_tail(
            &format!(
                "服务未就绪。请查看日志: {}",
                runtime::log_file().display()
            ),
            &tail,
        ));
    }
    // 就绪后订阅事件流：回合完成/审批请求 → 原生通知与任务栏闪烁
    // （launch_url 供 ≥0.1.2 的 token→cookie 交换；≤0.1.1 用不到也无害）
    crate::events::spawn(app, &running.base_url, &running.launch_url);
    // 壳侧换证：GET launch_url 拿 Set-Cookie，导航前置注入 webview——
    // macOS WKWebView 对 303 重定向响应 Set-Cookie 的落盘不可靠（实机 401 故障）
    let auth_cookie = crate::readiness::exchange_cookie(&running.launch_url);
    webview::navigate_to_harness(app, &running.launch_url, auth_cookie.as_deref());
    Ok(())
}

/// 完整启动序列：自举 → spawn → URL 解析 → HTTP 就绪 → 放行导航 → 进 Harness UI。
/// 手动重启与守护自动重启共用；整个流程持 `restarting` 闸锁，在途时本调用排队等待
/// （FlowGate 排队语义）——守护线程检测到退出后的重启意图不再被静默丢弃。
pub fn start_service(app: &tauri::AppHandle) -> Result<(), String> {
    let state: tauri::State<AppState> = app.state();
    state.restarting.acquire();
    let result = start_service_locked(app);
    state.restarting.release();
    result
}

/// 收掉当前子进程（若有）：整树击杀并 wait 回收，child 句柄清空（守护线程随之失活）。
/// 锁只护句柄摘取（guard 随 let 语句即释放）：击杀/回收可能耗时秒级，不占着 child 锁挡住守护线程。
pub fn stop_child(app: &tauri::AppHandle) {
    let state: tauri::State<AppState> = app.state();
    let child = state.child.lock().unwrap().take();
    if let Some(mut child) = child {
        kill_tree(child.id() as u32);
        let _ = child.wait();
    }
}

/// 收掉当前本地回环反代（若有）：关闭回环监听，活动连接按各自框架自然收尾
/// （尽力而为，见 remote_proxy 模块注释）。与 stop_child 同款手法：锁只护句柄摘取。
pub fn stop_proxy(app: &tauri::AppHandle) {
    let state: tauri::State<AppState> = app.state();
    let proxy = state.proxy.lock().unwrap().take();
    if let Some(proxy) = proxy {
        proxy.stop();
    }
}

/// 远程连接序列：收旧反代 → 起新反代 → 经反代全路径探活 → 代理 origin 入放行表 →
/// 事件流直连网关（带凭证）→ 导航（经 pair?token= 种 cookie）。
/// 页面以 http://127.0.0.1:<port>（反代）加载：dsh 视为本机浏览器（模型/设置完整可用），
/// 回环天然是安全上下文；代理自动注入 x-remote-token，探活无须手工带头。
/// 与 start_service 共用同一把 `restarting` 闸锁，防本地/远程并发双拉；远程模式不落
/// child 句柄（子进程归远端管），守护线程因 child=None 自然失活，不会误拉本地服务。
/// 整个流程持闸锁，在途时本调用排队等待（FlowGate 排队语义）。
pub fn connect_remote_flow(app: &tauri::AppHandle) -> Result<(), String> {
    let state: tauri::State<AppState> = app.state();
    state.restarting.acquire();
    let result = connect_remote_flow_locked(app);
    state.restarting.release();
    result
}

/// 远程连接序列锁内主体（须持 `restarting` 闸锁调用，不再重复取锁）。
fn connect_remote_flow_locked(app: &tauri::AppHandle) -> Result<(), String> {
    let state: tauri::State<AppState> = app.state();
    // 收掉上一轮反代（若有）：重连/换实例时旧监听端口与旧 origin 一并作废
    stop_proxy(app);
    // 清空 webview 浏览数据：cookie 按域名（不含端口）累积，本地会话/历次配对/
    // 登录的 cookie 全堆在 127.0.0.1 名下，Cookie 头一旦超反代 64KB 上限，代理
    // 直接断开（远程页一个请求都发不出去）——连接前清一次，所需 cookie 由
    // pair?token= 与 web-auth 桥在导航中重新种齐；本地会话 cookie 切回本地时
    // 由壳侧换证自动重种
    crate::webview::clear_browsing_data(app);
    let cfg = crate::remote::load().ok_or("尚未配对远程实例，请先输入地址与配对码")?;
    // 配置在场但 token 为空 ⇒ remote.json 是 tokenEnc 形状且解密失败（DPAPI 绑定
    // 用户+机器：换账户/重装系统后解不开）。与「尚未配对」区分，给出明确的重配指引。
    if cfg.token.is_empty() {
        return Err("凭证无法解密，请重新配对远程实例".into());
    }
    status::set(app, &format!("连接远程实例 {}…", cfg.address));
    // remote_proxy::start 是 async，而本函数是跑在专用 std 线程上的同步流程
    // （命令层/setup 均另起线程调用），用 tauri::async_runtime::block_on 在本线程
    // 内联完成（与 tray.rs 的 block_on 用法一致）：保住「启动→探活→失败即停」
    // 的顺序式错误处理形状，不必把一串调用方改成 async。std::thread 不携带
    // tokio 运行时上下文，这里 block_on 不会踩「runtime 内再起 runtime」。
    let proxy = tauri::async_runtime::block_on(crate::remote_proxy::start(
        crate::remote_proxy::ProxyConfig {
            origin: cfg.origin.clone(),
            token: cfg.token.clone(),
            address: cfg.address.clone(),
        },
    ))?;
    *state.proxy.lock().unwrap() = Some(proxy.clone());
    let proxy_origin = format!("http://127.0.0.1:{}", proxy.port);
    // 链路就绪判定（两段式，rc.1 起 dsh web 自带登录认证，探活不再死等 2xx）：
    // ① 网关凭证直查：pair?token= 303 = 令牌有效（403/超时 = 失效，快速失败并指引重连）
    // ② 链路可达：代理 / 任意 HTTP 应答（含上游登录墙 401）= 网关→上游通——
    //    放行导航，rc.1 登录墙由用户在 webview 内交互完成（webview 会话随后持续有效）
    if !crate::readiness::gateway_token_ok(&cfg.origin, &cfg.token) {
        stop_proxy(app);
        return Err(format!(
            "远程实例 {} 的凭证已失效（请在远程实例窗口重新连接，将自动换新票；若提示未登录请先登录御符账号）",
            cfg.address
        ));
    }
    if !crate::readiness::wait_http_reachable(
        &format!("{proxy_origin}/"),
        Duration::from_secs(HEALTH_WAIT_SECS),
    ) {
        stop_proxy(app);
        return Err(format!("无法连接远程实例 {}（超时或凭证失效）", cfg.address));
    }
    // 凭证有效才放行导航与事件流：origin 换成代理回环 origin，导航守卫同步收紧
    *state.origin.lock().unwrap() = Some(proxy_origin.clone());
    // 壳通知仍直连网关（不经代理：少一跳，事件流 WS 直连）
    crate::events::spawn_remote(app, &cfg.origin, &cfg.token);
    // 经 pair?token= 导航：网关 303 + Set-Cookie 种下 webview 凭证后落到 /
    // （同 dsh 一次性 token 心智；必须原生导航——跨站发起的页面导航不带
    // SameSite=Strict 的 cookie，理由同 navigate_to_harness 注释）。
    // 303 的相对 Location 落回代理 origin，cookie 即种在页面 origin（127.0.0.1:port）。
    // 远程模式不壳侧换证（auth_cookie=None）：网关凭证走 webview 自己的 pair?token 流程。
    webview::navigate_to_harness(
        app,
        &format!("{proxy_origin}/__remote/pair?token={}", cfg.token),
        None,
    );
    Ok(())
}

/// 切回本地模式（加载页 switch_to_local 命令与托盘「断开远程，回到本地」共用）：
/// 整个流程持 `restarting` 闸锁：收尾本地 child/反代 → 模式翻转并落盘 → 托盘菜单
/// 重建 → 撤 origin 回加载页 → 重启序列（start_service_locked，锁内主体不再重复取锁）。
/// 并发流程排队等待，流程原子性保证不再有「锁外收尾 vs 在途启动」的中途分叉。
pub fn switch_to_local_flow(app: &tauri::AppHandle) {
    let state: tauri::State<AppState> = app.state();
    state.restarting.acquire();
    let result = (|| -> Result<(), String> {
        // 防御性收尾：正常远程模式 child 恒为 None，但升级运行时等路径可能在远程模式下
        // 留下本地 child——不清掉会让 start_service 双拉本地实例
        stop_child(app);
        // 收掉远程反代：页面即将回本地加载页，回环监听不再有流量
        stop_proxy(app);
        *state.origin.lock().unwrap() = None;
        *state.mode.lock().unwrap() = "local";
        crate::remote::save_mode("local");
        // 模式已翻转：托盘菜单换成本地菜单（set_menu 内部自派发主线程，任意线程可调）
        crate::tray::rebuild(app);
        // 先落一帧本地模式状态再回加载页：首帧轮询不再重放上一帧的远程错误态
        status::set(app, "正在切换到本地模式…");
        webview::navigate_to_loader(app);
        start_service_locked(app)
    })();
    state.restarting.release();
    if let Err(err) = result {
        status::fail(app, &err);
    }
}

/// 连接已保存的远程实例（托盘「已保存的远程实例」子菜单，D2 多实例）：
/// 先在后台线程验活缓存票（服务端 TTL 24h，死票复用只会撞「凭证已失效」死路），
/// 有效（或状态未知）才解密升级为活动 remote.json → 翻模式 → 走既有 restart_by_mode
/// 远程序列（FlowGate 排队/托盘重建/连接屏全复用）；网关 403 权威判死则清除该条目
/// （含同名活动票）并指引走远程实例窗口登录换票。token 解密失败给出重新配对文案。
pub fn connect_saved(app: &tauri::AppHandle, address: &str) {
    let Some(cfg) = crate::remote::load_saved(address) else {
        crate::status::fail(app, "已保存实例的凭证无法读取，请在连接屏重新配对");
        return;
    };
    // 验活放后台线程：探测含网络 IO（读超时 5s），不能卡菜单/主线程；
    // 决策后的后续动作照原样回主线程执行（tray 重建等保持原线程语义）。
    let handle = app.clone();
    let addr = address.to_string();
    std::thread::spawn(move || {
        let verdict = crate::readiness::gateway_token_state(&cfg.origin, &cfg.token);
        let ui = handle.clone();
        let _ = ui.run_on_main_thread(move || {
            if verdict == Some(false) {
                // 权威死票：清缓存（已存条目 + 同名活动票），指引走账号换票。
                crate::remote::forget_saved(&addr);
                if crate::remote::load().map(|c| c.address) == Some(addr.clone()) {
                    let _ = std::fs::remove_file(crate::remote::config_path());
                }
                crate::status::fail(
                    &handle,
                    "已保存实例的凭证已过期（已清除）。请打开远程实例窗口登录御符账号后重新连接，将自动换新票",
                );
                return;
            }
            if crate::remote::save(&cfg).is_err() {
                crate::status::fail(&handle, "保存活动实例失败");
                return;
            }
            crate::remote::save_mode("remote");
            let state: tauri::State<AppState> = handle.state();
            *state.mode.lock().unwrap() = "remote";
            crate::tray::rebuild(&handle);
            crate::status::set(&handle, &format!("正在连接已保存的远程实例 {addr}…"));
            restart_by_mode(&handle);
        });
    });
}

/// 托盘「重启服务」/ 重启命令的统一入口：按当前模式分派。整个流程持同一把闸锁
/// （排队 acquire），且**模式读取移入锁内**——排队等到的时点模式可能已被前一流程
/// 翻转，锁外读是脏读。本地/远程分支共用收尾段（stop_child + stop_proxy；本地模式
/// proxy 恒为 None，stop 是无害空转），再按模式进入对应启动序列。
pub fn restart_by_mode(app: &tauri::AppHandle) {
    let state: tauri::State<AppState> = app.state();
    state.restarting.acquire();
    let result = (|| -> Result<(), String> {
        // 远程重连前先收掉残留 child 与旧反代（connect_remote_flow_locked 开头还会再兜一道）
        stop_child(app);
        stop_proxy(app);
        *state.origin.lock().unwrap() = None;
        webview::navigate_to_loader(app);
        if *state.mode.lock().unwrap() == "remote" {
            status::set(app, "正在重连远程实例…");
            connect_remote_flow_locked(app)
        } else {
            status::set(app, "正在重启服务…");
            start_service_locked(app)
        }
    })();
    state.restarting.release();
    if let Err(e) = result {
        status::fail(app, &e);
    }
}

/// 服务守护：意外退出时按次数上限自动重启。
pub fn watch_child(app: &tauri::AppHandle) {
    loop {
        std::thread::sleep(Duration::from_secs(3));
        // 官方 Windows 后端的共享桌面服务意外退出时重拉（没在托管时是空转）；连续没起来
        // 只提示一次（同 start_service_locked）
        let notes = crate::cua_shared_service::keep();
        if !notes.is_empty() && !CUA_SERVICE_NOTIFIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            crate::notifications::present(app, "电脑操作", &notes.join("\n"));
        }
        let state: tauri::State<AppState> = app.state();
        if state.restarting.is_held() {
            continue;
        }
        let exited = {
            let mut guard = state.child.lock().unwrap();
            match guard.as_mut() {
                None => false, // 尚未启动或已被接管/退出
                Some(child) => matches!(child.try_wait(), Ok(Some(_))),
            }
        };
        if !exited {
            continue;
        }
        // 子进程意外退出：清空句柄，按次数上限自动重启
        state.child.lock().unwrap().take();
        let mut restarts = state.restarts.lock().unwrap();
        if *restarts >= MAX_AUTO_RESTARTS {
            drop(restarts);
            status::fail(app, "服务多次异常退出，已停止自动重启，请查看日志。");
            return;
        }
        *restarts += 1;
        let n = *restarts;
        drop(restarts);
        status::set(app, &format!("服务异常退出，正在自动重启（第 {n} 次）…"));
        if let Err(e) = start_service(app) {
            status::fail(app, &e);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /* ── 退出判定窗口（对齐官方 quit-inspection：活跃/刚活跃/刚审批都算有任务） ── */

    #[test]
    fn recent_activity_window_covers_turn_and_approval() {
        // 判定窗口是 120 秒；0 表示「从未观测到」，永远不算任务（事件流没连上时不误报）
        let now: u64 = 1_000_000;
        let within = |ms: u64| ms != 0 && now.saturating_sub(ms) < 120_000;
        assert!(!within(0), "从未观测到活动时不应判定为有任务");
        assert!(within(now - 1), "刚结束的回合应仍在窗口内");
        assert!(within(now - 119_000), "119 秒内仍算有任务");
        assert!(!within(now - 121_000), "超过 2 分钟不再算有任务");
        // 时钟回拨（now < ms）时 saturating_sub 归零 → 算作刚活跃，宁可多问一次
        assert!(within(now + 5_000), "时钟回拨应按刚活跃处理（保守）");
    }

    /// 确认框超时上限必须存在且足够短：系统关机只给几秒，长超时会把我们变成
    /// 关机阻塞者。上限存在的意义是「超时按继续处理」。
    #[test]
    fn confirm_timeout_is_bounded() {
        assert!(CONFIRM_TIMEOUT <= std::time::Duration::from_secs(60), "超时过长会拖住系统关机");
        assert!(CONFIRM_TIMEOUT >= std::time::Duration::from_secs(10), "超时过短用户来不及读");
    }

    #[test]
    fn parses_v0_1_2_token_url_keeping_token_and_origin() {
        let line = "dsh web: http://127.0.0.1:44182/?token=AbC-123_xYz0 (LAN: http://192.168.1.5:44182/?token=AbC-123_xYz0)";
        let (base, launch) = parse_web_url(line).unwrap();
        assert_eq!(base, "http://127.0.0.1:44182");
        assert_eq!(launch, "http://127.0.0.1:44182/?token=AbC-123_xYz0");
    }

    #[test]
    fn parses_plain_url_without_token() {
        let (base, launch) = parse_web_url("dsh web: http://127.0.0.1:8080/").unwrap();
        assert_eq!(base, "http://127.0.0.1:8080");
        assert_eq!(launch, "http://127.0.0.1:8080/");
    }

    #[test]
    fn skips_non_loopback_and_hint_lines() {
        assert!(parse_web_url("dsh web: http://192.168.1.5:8080/").is_none());
        assert!(parse_web_url("dsh web: opening the default browser; pass --no-open to disable").is_none());
        assert!(parse_web_url("listening on port 8080").is_none());
    }

    /* ── 就绪地址一致性（同世代唯一事实） ── */
    #[test]
    fn accept_ready_first_wins_repeat_ignored_conflict_rejected() {
        let mut seen: Option<(String, String)> = None;
        // 首次命中：返回地址并定格
        let first = accept_ready(&mut seen, "dsh web: http://127.0.0.1:4418/?token=t1").unwrap();
        assert_eq!(first, Some(("http://127.0.0.1:4418".into(), "http://127.0.0.1:4418/?token=t1".into())));
        // 同地址重复报（正常日志重放/多行）：忽略，不冲突
        assert_eq!(
            accept_ready(&mut seen, "dsh web: http://127.0.0.1:4418/?token=t1").unwrap(),
            None
        );
        // 不同地址：冲突错误，保留首次事实
        let err = accept_ready(&mut seen, "dsh web: http://127.0.0.1:9999/").unwrap_err();
        assert!(err.contains("4418") && err.contains("9999"), "{err}");
        assert_eq!(seen.as_ref().unwrap().0, "http://127.0.0.1:4418");
        // 非 URL 行：始终 Ok(None)
        assert_eq!(accept_ready(&mut seen, "listening on 8080").unwrap(), None);
    }

    /* ── 启动期输出尾环（诊断留证） ── */
    #[test]
    fn tail_ring_keeps_last_lines_and_truncates_by_chars() {
        let mut tail = VecDeque::new();
        for i in 0..(TAIL_LINES + 10) {
            push_tail(&mut tail, &format!("line-{i}"));
        }
        assert_eq!(tail.len(), TAIL_LINES);
        let text = tail_text(&tail);
        assert!(text.contains(&format!("line-{}", TAIL_LINES + 9)), "保留最新行");
        assert!(!text.contains("line-0"), "最旧行应被挤出");

        // 按字符截断：多字节 UTF-8 不切半
        let mut long = VecDeque::new();
        push_tail(&mut long, &"错".repeat(TAIL_MAX_CHARS + 100));
        let t = tail_text(&long);
        assert_eq!(t.chars().count(), TAIL_MAX_CHARS + 1); // 1 个省略号 + 截断正文
        assert!(t.starts_with('…'));

        // 空尾环 → 空摘要，with_tail 原样返回不拼空段
        let empty = VecDeque::new();
        assert_eq!(tail_text(&empty), "");
        assert_eq!(with_tail("失败原因", &tail_text(&empty)), "失败原因");
        assert!(with_tail("失败原因", &tail_text(&tail)).contains("最近输出"));
    }

    /* ── 进程登记（D3 冷启动孤儿缺口：登记内容与占位语义） ── */
    #[test]
    fn pid_record_json_carries_shell_child_and_port() {
        let rec: PidRecord = serde_json::from_str(&pid_record_json(1234, 44182).unwrap()).unwrap();
        assert_eq!(rec.shell_pid, std::process::id());
        assert_eq!(rec.child_pid, 1234);
        assert_eq!(rec.port, 44182);
    }

    #[test]
    fn cold_start_early_record_uses_zero_port_placeholder() {
        // 冷启动修复：spawn 成功即刻登记，此时端口未知（--port 0 由 OS 分配）以 0 占位；
        // cleanup_stale_orphan 只读 pid 字段做孤儿识别，占位不影响
        let rec: PidRecord = serde_json::from_str(&pid_record_json(42, 0).unwrap()).unwrap();
        assert_eq!(rec.child_pid, 42);
        assert_eq!(rec.port, 0);
    }

    /* ── Node 崩溃横幅识别（0.1.18 崩溃快速失败） ── */
    #[test]
    fn crash_banner_matches_node_version_line() {
        assert_eq!(
            crash_banner("[err] Node.js v24.19.0").as_deref(),
            Some("Node.js v24.19.0")
        );
        assert_eq!(crash_banner("Node.js v20.11.1").as_deref(), Some("Node.js v20.11.1"));
    }

    #[test]
    fn crash_banner_ignores_mentions_and_non_banner_lines() {
        // 错误信息中途出现「Node.js」字样不算横幅
        assert!(crash_banner("[err] Error: requires Node.js v24 or later").is_none());
        assert!(crash_banner("[err]     at async boot (file:///.../boot.js:1:1)").is_none());
        assert!(crash_banner("").is_none());
    }

    #[test]
    fn spawn_signal_ready_and_crashed_are_distinct() {
        let ready = SpawnSignal::Ready("http://127.0.0.1:1".into(), "http://127.0.0.1:1/".into());
        let crashed = SpawnSignal::Crashed("Error: boom（Node.js v24.19.0）".into());
        assert_ne!(ready, crashed);
        assert_eq!(
            ready,
            SpawnSignal::Ready("http://127.0.0.1:1".into(), "http://127.0.0.1:1/".into())
        );
    }

     #[test]
     fn base_url_port_parses_origin_or_falls_back_to_zero() {
         assert_eq!(base_url_port("http://127.0.0.1:44182"), 44182);
         assert_eq!(base_url_port("http://127.0.0.1"), 0);
     }

    #[test]
    fn local_plugin_hint_extracts_pkg_and_source_dir() {
        let line = "Error: failed to import loader entry redact (@dsh-extra/dsh-redact): Cannot find package '@deepseek-ai/schemastery' imported from E:\\Code\\digital-twin\\dsh-redact\\lib\\index.js";
        let hint = local_plugin_hint(line).unwrap();
        assert!(hint.contains("@deepseek-ai/schemastery"), "{hint}");
        assert!(hint.contains("pnpm install"), "{hint}");
        assert!(hint.contains("E:\\Code\\digital-twin\\dsh-redact\\lib\\index.js"), "{hint}");
        // 非此类崩溃：不给提示
        assert!(local_plugin_hint("Error: dsh: cannot resolve profile bundle \"x\"").is_none());
        assert!(local_plugin_hint("Error: ECONNREFUSED").is_none());
    }

    /* ── profile bundle 失联的响应式自愈（真实故障 2026-09） ── */
    #[test]
    fn bundle_error_detection_matches_whole_message() {
        assert!(is_profile_bundle_error(
            "服务提前退出，未报告监听地址（Error: dsh: cannot resolve profile bundle \"dsh-better-sidebar\" …）（Node.js v24.19.0）"
        ));
        assert!(is_profile_bundle_error("Error: dsh: cannot resolve profile bundle \"x\""));
        assert!(!is_profile_bundle_error("Error: ECONNREFUSED 127.0.0.1:443"));
        assert!(!is_profile_bundle_error("服务在 180 秒内未报告监听地址"));
    }

    #[test]
    fn bundle_error_extracts_profile_from_fix_hint_first() {
        // 真实崩溃消息（Windows 路径 + 修复提示并存）：提示里的名字优先
        let msg = "Error: dsh: cannot resolve profile bundle \"dsh-better-sidebar\" from the dsh installation or C:\\Users\\lome\\AppData\\Local\\dsh-desktop\\home\\profiles\\web; run 'dsh plugin --profile web install' if its dependency is not installed";
        assert_eq!(profiles_from_bundle_error(msg), Some(vec!["web".to_string()]));
        // Unix 路径无修复提示：从 profiles/<name> 路径段取
        let unix = "Error: dsh: cannot resolve profile bundle \"x\" or /home/lome/Library/Application Support/dsh-desktop/home/profiles/web; dependency missing";
        assert_eq!(profiles_from_bundle_error(unix), Some(vec!["web".to_string()]));
        // 提示存在但紧跟非名字字符：跳过该处继续找路径段
        let odd = "hint: run 'dsh plugin --profile  install'; profiles\\web is the dir";
        assert_eq!(profiles_from_bundle_error(odd), Some(vec!["web".to_string()]));
        // 无关消息：None（调用方兜底全量补装）
        assert_eq!(profiles_from_bundle_error("Error: boom"), None);
    }
}
