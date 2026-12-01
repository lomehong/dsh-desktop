//! Windows 电脑操作提供方切换（v0.1.94，2026-12-01）。
//!
//! 背景：cua 组合包在 Windows 上启用的原生提供方 `@deepseek-ai/dsh-cua-windows` 需要
//! `dsh-cua-windows.exe`，而上游从未公开发布过它（2026-12-01 逐项查实）：
//!  - npm 包（0.2.3-alpha.1 → alpha.3）不含 `native/`，上游 README 自述「通过 npm 安装
//!    的包不含 Windows helper，x64 可使用独立 ZIP」；
//!  - 打包该 ZIP 的 workflow（`cua-helper-package-windows.yml`）只产出保留 14 天的 GitHub
//!    Actions 构建产物，不进 npm / release / CDN，且运行记录为 0；
//!  - GitHub release 全部零附件；官方 Windows 桌面程序停在 0.2.2-rc.5，早于该包出现。
//! 插件页因此恒为「异常」（后端 ENOENT，`cuaAccess` 服务不可用）。
//!
//! 官方另有与 dsh 同版本、同一发布者的提供方
//! `@deepseek-ai/dsh-experimental-computer-use-cua-driver-native`：依赖
//! `@trycua/cua-driver@0.28.0`，Windows 二进制来自官方 npm 包
//! `@trycua/cua-driver-win32-x64-msvc@0.28.0`（预编译）。2026-12-01 本机隔离实测：壳自带
//! Node 24.19.0 下加载 60ms、列出 56 个工具、在屏窗口 15 项、单窗口截图 649KB。
//!
//! 电脑操作提供方的注册是独占的：启用它必须停用 `cua-windows`。本模块只做「用官方件
//! 切换」——不编译、不自行分发二进制、不改上游包：插件经官方命令
//! `dsh plugin --profile <name> add|remove <pkg>@<dsh 版本>` 安装；组合经 profile 自己的
//! 覆盖层 `cordis.patch.yml` 调整，与用户手改等效，只是机器代劳并留备份。入口是命令行
//! `--cua-provider <cua-driver-native|cua-windows>`，不自动改任何 profile。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{install, runtime, status, supervisor};
use tauri::Manager;

/// 官方 Cua Driver 提供方（上游标为实验性），版本与 dsh 运行时一一对应。
const NATIVE_PLUGIN: &str = "@deepseek-ai/dsh-experimental-computer-use-cua-driver-native";
/// cua 组合包：`dsh.profile.bundles` 里选了它的 profile 才涉及切换。
const CUA_BUNDLE: &str = "@deepseek-ai/dsh-cua-bundle";
/// 改动前备份的 profile 文件（存在才备）。
const BACKUP_FILES: [&str; 4] = [
    "package.json",
    "cordis.patch.yml",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
];
/// 托管块首尾标记。块以一个空行开头、以换行结尾，移除时连同空行一并摘掉，
/// 从而「追加 → 移除」对原文件逐字节还原。
const BEGIN: &str =
    "# >>> dsh-desktop: windows-computer-use begin（本段由 --cua-provider 管理，勿手改）>>>";
const END: &str = "# <<< dsh-desktop: windows-computer-use end <<<";

/// 可切换的电脑操作提供方。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    /// 官方 Cua Driver 原生 SDK 提供方（启用它，停用 cua-windows）。
    CuaDriverNative,
    /// 还原为组合包默认的 cua-windows（上游尚未发布其后端，插件页仍会显示异常）。
    CuaWindows,
}

impl Provider {
    fn parse(spec: &str) -> Option<Self> {
        match spec {
            "cua-driver-native" => Some(Self::CuaDriverNative),
            "cua-windows" => Some(Self::CuaWindows),
            _ => None,
        }
    }
}

/* ── 覆盖层托管块（纯函数，便于单测） ── */

/// 文件原有的换行风格，托管块跟随。
fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn block_range(text: &str) -> Option<(usize, usize)> {
    let begin = text.find(BEGIN)?;
    let end = text.find(END).filter(|e| *e > begin)?;
    Some((begin, end + END.len()))
}

/// 文件里是否已有托管块（按注释标记识别）。
pub(crate) fn has_block(text: &str) -> bool {
    block_range(text).is_some()
}

/// 文件里是否已经引用了官方 Cua Driver 插件——不论是不是本命令写入的。
/// 防重复追加：别的工具改写覆盖层时可能抹掉注释标记，或用户自己手加过条目；
/// 此时再插入一份同 id 条目会让 dsh 加载器因 id 冲突拒绝整层覆盖。
fn references_native_plugin(text: &str) -> bool {
    text.contains(NATIVE_PLUGIN)
}

/// 追加托管块；已有标记则原位替换；已被引用但无标记（非本命令写入）则原样返回。
/// 文件其余内容逐字节不动。
pub(crate) fn upsert_block(text: &str) -> String {
    if block_range(text).is_none() && references_native_plugin(text) {
        return text.to_string();
    }
    let nl = newline_of(text);
    let block = format!(
        "- id: cua-windows{nl}  name: '@deepseek-ai/dsh-cua-windows'{nl}  disabled: true{nl}\
         - insert:{nl}    - id: cua-driver-native{nl}      name: '{NATIVE_PLUGIN}'{nl}"
    );
    match block_range(text) {
        Some((begin, end)) => {
            let mut out = String::with_capacity(text.len() + block.len());
            out.push_str(&text[..begin]);
            out.push_str(BEGIN);
            out.push_str(nl);
            out.push_str(&block);
            out.push_str(END);
            out.push_str(&text[end..]);
            out
        }
        None => {
            let mut out = text.to_string();
            if !out.is_empty() && !out.ends_with(nl) {
                out.push_str(nl);
            }
            // 以空行与用户内容隔开
            out.push_str(nl);
            out.push_str(BEGIN);
            out.push_str(nl);
            out.push_str(&block);
            out.push_str(END);
            out.push_str(nl);
            out
        }
    }
}

/// 移除托管块；不存在则原样返回。
pub(crate) fn remove_block(text: &str) -> String {
    let Some((begin, end)) = block_range(text) else {
        return text.to_string();
    };
    let nl = newline_of(text);
    let mut start = begin;
    // 只摘托管块自带的那个分隔空行：它前面是行尾换行（原文件以换行结尾，可逐字节还原），
    // 或者它前面什么都没有（空文件）时才摘，避免吃掉用户内容所需的行尾
    let separator = start - nl.len();
    if text[..start].ends_with(&format!("{nl}{nl}")) || separator == 0 {
        start = separator;
    }
    let mut end = end;
    if text[end..].starts_with(nl) {
        end += nl.len();
    }
    format!("{}{}", &text[..start], &text[end..])
}

/* ── profile 选择 ── */

fn profile_has_cua_bundle(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            let bundles = v.get("dsh")?.get("profile")?.get("bundles")?.as_array()?;
            Some(bundles.iter().any(|b| b.as_str() == Some(CUA_BUNDLE)))
        })
        .unwrap_or(false)
}

/// `profiles_root` 下选了 cua 组合包的 profile 名（按名排序）。
pub(crate) fn target_profiles_under(profiles_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(profiles_root) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir() && profile_has_cua_bundle(&e.path()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// profile 的依赖表里是否列有 `pkg`（还原时据此决定要不要跑官方卸载命令）。
fn profile_dep_has(dir: &Path, pkg: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("dependencies")?.get(pkg).cloned())
        .is_some()
}

fn target_profiles() -> Vec<String> {
    target_profiles_under(&install::dsh_home().join("profiles"))
}

/// 是否已有 profile 切换到官方 Cua Driver 提供方（已切换的机器不再提示后端缺失）。
pub fn any_profile_switched() -> bool {
    target_profiles()
        .iter()
        .any(|name| profile_switch_state(name) != SwitchedState::NotSwitched)
}

/// 是否有 profile 启用了电脑操作组合包（没启用的机器与后端缺失无关，不该被打扰）。
pub fn any_profile_targeted() -> bool {
    !target_profiles().is_empty()
}

/* ── 官方命令 ── */

fn pump<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    })
}

/// 子进程结果：是否成功、stderr 摘要（进结果文案）、以及完整 stderr 是否属于
/// 「文件访问被拒/被占用」（判定必须看全文，见 summary_of）。
#[derive(Debug)]
struct Outcome {
    success: bool,
    stderr_tail: String,
    access_refused: bool,
}

/// 失败摘要：优先取报错行（含 error / code: / errno / syscall 的非空行）前 3 条，没有则
/// 取末尾 3 行；整体截断到 400 字符。
///
/// 不能只取末尾几行：Node 未捕获异常的要点在首行（`Error: EPERM: operation not
/// permitted, open '…'`），末尾只有 `errno/code/syscall/path`、`}` 和版本号。
/// 2026-12-01 实机因此只看到 `path: … | } | Node.js v24.19.0`，EPERM 字样不在其中。
fn summary_of(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let looks_like_error = |l: &str| {
        let s = l.to_ascii_lowercase();
        s.contains("error") || s.contains("code:") || s.contains("errno") || s.contains("syscall")
    };
    let mut picked: Vec<&str> = lines.iter().copied().filter(|l| looks_like_error(l)).take(3).collect();
    if picked.is_empty() {
        picked = lines.iter().rev().take(3).rev().copied().collect();
    }
    let mut s = picked.join(" | ");
    if s.chars().count() > 400 {
        s = s.chars().take(400).collect::<String>() + "…";
    }
    s
}

/// 官方命令是否因「文件访问被拒/被占用」而失败。**必须传完整 stderr**：错误码不一定
/// 落在摘要里。只识别错误码，不猜来源。
///
/// 这个拒绝跟启动方式有关而不是跟时间有关（2026-12-01 实机）：同一个 node.exe、同一条
/// 官方命令、同一个 package.json.lock——19:54 在已安装应用里执行成功；22:38 与 23:02
/// 从双击的 cmd 启动调试版执行，跨 24 分钟都被拒。同一上下文里重试多半还是被拒，留
/// 3 次重试只为排除偶发占用；连续被拒时的出路是换到应用内（托盘菜单）执行。
fn is_transient_access_error(stderr: &str) -> bool {
    stderr.contains("EPERM") || stderr.contains("EBUSY")
}

/// 运行一条命令，stdout/stderr 落日志；超过上限整树击杀并报错（不同步无限等待：
/// 环境把子进程挂起有整壳卡死前科，见 web_supports_no_open 注释）。
fn run_logged(c: &mut Command, cap: Duration) -> Result<Outcome, String> {
    let mut log = runtime::open_log_append();
    let mut child = runtime::no_window(c)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("进程启动失败：{e}"))?;
    let streams = [pump(child.stdout.take()), pump(child.stderr.take())];
    let deadline = Instant::now() + cap;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    supervisor::kill_tree(child.id() as u32);
                    let _ = child.wait();
                    return Err(format!("超过 {} 秒未结束，已终止", cap.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => {
                supervisor::kill_tree(child.id() as u32);
                let _ = child.wait();
                return Err(format!("等待进程失败：{e}"));
            }
        }
    };
    let mut stderr = Vec::new();
    for (i, stream) in streams.into_iter().enumerate() {
        if let Ok(bytes) = stream.join() {
            if let Some(f) = log.as_mut() {
                let _ = f.write_all(&bytes);
            }
            if i == 1 {
                stderr = bytes;
            }
        }
    }
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    Ok(Outcome {
        success: status.success(),
        // 判定看全文，摘要只负责展示
        access_refused: !status.success() && is_transient_access_error(&stderr),
        stderr_tail: summary_of(&stderr),
    })
}

/// 官方命令：`dsh plugin --profile <name> <add|remove> <pkg>[@<version>]`。
/// 失败文案带 stderr 摘要；文件访问被拒/被占用时最多重试 3 次、间隔 20 秒，连续被拒
/// 则提示改到应用内（托盘菜单）执行。
fn official_plugin_cmd(profile: &str, action: &str, spec: &str) -> Result<(), String> {
    const ATTEMPTS: u32 = 3;
    let mut last = String::new();
    for attempt in 1..=ATTEMPTS {
        let Some(mut c) = install::dsh_cli_command() else {
            return Err("便携运行时未就绪，无法执行 dsh plugin".into());
        };
        c.args(["plugin", "--profile", profile, action, spec]);
        let outcome = run_logged(&mut c, Duration::from_secs(600))?;
        if outcome.success {
            return Ok(());
        }
        last = outcome.stderr_tail;
        log(&format!(
            "{profile}：dsh plugin {action} {spec} 第 {attempt}/{ATTEMPTS} 次失败：{}",
            if last.is_empty() { "（无 stderr 输出）".to_string() } else { last.clone() }
        ));
        if !outcome.access_refused {
            return Err(format!("官方命令失败：{}", if last.is_empty() { "见日志" } else { &last }));
        }
        if attempt < ATTEMPTS {
            std::thread::sleep(Duration::from_secs(20));
        }
    }
    Err(format!(
        "官方命令连续 {ATTEMPTS} 次因文件访问被拒而失败（{last}）。\n\
         这个拒绝与启动方式有关：经命令行或脚本启动时会被拒，在正常启动的应用里执行则有\
         成功记录。请从开始菜单正常启动 DSH Desktop 后，用托盘菜单「电脑操作」重试"
    ))
}

fn log(msg: &str) {
    if let Some(mut f) = runtime::open_log_append() {
        let _ = writeln!(f, "[cua-provider] {msg}");
    }
}

fn profiles_root() -> PathBuf {
    install::dsh_home().join("profiles")
}

/// 改动前备份各 profile 的清单与覆盖层等文件（存在才备）。
fn backup_profiles(profiles: &[String], stamp: u64) -> Result<PathBuf, String> {
    let dir = runtime::runtime_root()
        .join("cache")
        .join(format!("cua-provider-backup-{stamp}"));
    for name in profiles {
        for file in BACKUP_FILES {
            let src = profiles_root().join(name).join(file);
            if !src.is_file() {
                continue;
            }
            let dst = dir.join(name).join(file);
            let parent = dst.parent().ok_or("备份路径无父目录")?;
            std::fs::create_dir_all(parent).map_err(|e| format!("备份目录创建失败（{}）：{e}", parent.display()))?;
            std::fs::copy(&src, &dst).map_err(|e| format!("备份失败（{}）：{e}", src.display()))?;
        }
    }
    Ok(dir)
}

/// 覆盖层相对「官方 Cua Driver 提供方」的状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SwitchedState {
    /// 未引用该插件（组合包默认的 cua-windows 在用）。
    NotSwitched,
    /// 已切换，且条目由本命令管理（有托管标记）。
    Managed,
    /// 已引用该插件，但条目不是本命令写的（无标记）——只读不写，避免重复插入。
    Unmanaged,
}

fn switched_state(text: &str) -> SwitchedState {
    if has_block(text) {
        SwitchedState::Managed
    } else if references_native_plugin(text) {
        SwitchedState::Unmanaged
    } else {
        SwitchedState::NotSwitched
    }
}

fn profile_switch_state(name: &str) -> SwitchedState {
    std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml"))
        .map(|t| switched_state(&t))
        .unwrap_or(SwitchedState::NotSwitched)
}

/// 对单个 profile 执行切换，返回一句结果描述。
fn switch_profile(name: &str, provider: Provider) -> Result<String, String> {
    let dir = profiles_root().join(name);
    let patch = dir.join("cordis.patch.yml");
    let text = std::fs::read_to_string(&patch).unwrap_or_default();
    let before = switched_state(&text);
    match provider {
        Provider::CuaDriverNative => {
            let version = install::installed_dsh_version()
                .ok_or("读不到已安装的 dsh 版本，无法确定插件版本")?;
            let spec = format!("{NATIVE_PLUGIN}@{version}");
            // 先装后改覆盖层：官方安装失败时不留下一行指向不存在包的配置
            install::ensure_pnpm_available()?;
            official_plugin_cmd(name, "add", &spec)?;
            let next = upsert_block(&text);
            if next != text {
                runtime::write_atomic(&patch, next.as_bytes())
                    .map_err(|e| format!("覆盖层写入失败（{}）：{e}", patch.display()))?;
            }
            match before {
                SwitchedState::Managed => {
                    log(&format!("{name}：插件已对齐 {spec}，覆盖层托管块已在位"));
                    Ok(format!("插件已对齐 {spec}，覆盖层无需变更"))
                }
                SwitchedState::Unmanaged => {
                    // 不追加：重复的同 id 条目会让 dsh 加载器拒绝整层覆盖
                    log(&format!("{name}：插件已对齐 {spec}；覆盖层已有非本命令写入的引用，未改动"));
                    Ok(format!("已安装 {spec}；覆盖层已有该插件的条目（非本命令写入），未改动"))
                }
                SwitchedState::NotSwitched => {
                    log(&format!("{name}：已安装 {spec}，覆盖层已追加托管块"));
                    Ok(format!("已安装 {spec}，覆盖层已追加托管块"))
                }
            }
        }
        Provider::CuaWindows => match before {
            SwitchedState::NotSwitched => Ok("未切换过，无需还原".to_string()),
            SwitchedState::Unmanaged => Err(
                "覆盖层里对该插件的引用不是本命令写入的（缺少托管标记），为避免误删没有改动；如需还原请手动删除相关条目".into(),
            ),
            SwitchedState::Managed => {
                let mut notes = vec!["覆盖层托管块已移除".to_string()];
                runtime::write_atomic(&patch, remove_block(&text).as_bytes())
                    .map_err(|e| format!("覆盖层写入失败（{}）：{e}", patch.display()))?;
                // 卸载尽力而为：覆盖层已不再引用该包，残留依赖无害
                if profile_dep_has(&dir, NATIVE_PLUGIN) {
                    match install::ensure_pnpm_available()
                        .and_then(|_| official_plugin_cmd(name, "remove", NATIVE_PLUGIN))
                    {
                        Ok(()) => notes.push("官方插件已卸载".to_string()),
                        Err(e) => {
                            log(&format!("{name}：[warn] 官方卸载命令未完成：{e}"));
                            notes.push(format!("官方卸载命令未完成（依赖仍留在清单里，无害）：{e}"));
                        }
                    }
                }
                log(&format!("{name}：已还原为 cua-windows（{}）", notes.join("；")));
                Ok(notes.join("；"))
            }
        },
    }
}

/// 停服务前的确认文案（纯函数便于单测）。还原时必须说清后果：上游没发布 cua-windows
/// 的后端，还原回去电脑操作就是不可用，不能让用户以为是「修回去」。
fn confirm_body(provider: Provider) -> String {
    match provider {
        Provider::CuaDriverNative => {
            "将把 Windows 电脑操作切换为官方 Cua Driver 提供方（上游标为实验性，无需编译）。\n\
             需要重启服务，会中断正在执行的任务。仍要继续吗？"
                .into()
        }
        Provider::CuaWindows => {
            "将还原为组合包默认的 cua-windows。上游尚未发布它的后端，还原后电脑操作不可用、\
             插件页会显示异常。\n需要重启服务，会中断正在执行的任务。仍要继续吗？"
                .into()
        }
    }
}

/// 托盘菜单用的当前状态：None = 没有 profile 启用电脑操作组合包（菜单项不出现）；
/// Some(CuaDriverNative) = 已切换（菜单项变为「还原」）；Some(CuaWindows) = 组合包默认。
pub fn current_choice() -> Option<Provider> {
    let profiles = target_profiles();
    if profiles.is_empty() {
        return None;
    }
    let switched = profiles
        .iter()
        .any(|name| profile_switch_state(name) != SwitchedState::NotSwitched);
    Some(if switched { Provider::CuaDriverNative } else { Provider::CuaWindows })
}

/// 切换 Windows 电脑操作提供方。`restart`：应用运行中调用时停服务、改完再启动；
/// 命令行冷启动（无实例在跑）传 false，只改文件后由调用方退出。
/// 返回给用户的结果文案。
pub fn apply(app: &tauri::AppHandle, spec: &str, restart: bool) -> Result<String, String> {
    let Some(provider) = Provider::parse(spec) else {
        return Err(format!("未知的提供方「{spec}」，可选：cua-driver-native / cua-windows"));
    };
    if !cfg!(windows) {
        return Err("电脑操作提供方切换只针对 Windows".into());
    }
    let profiles = target_profiles();
    if profiles.is_empty() {
        return Err("没有 profile 启用「自动电脑操作」组合包，无需切换".into());
    }
    log(&format!("开始：{spec}（profile：{}）", profiles.join("、")));

    let state: tauri::State<crate::AppState> = app.state();
    let remote = *state.mode.lock().unwrap() == "remote";
    if restart {
        if !supervisor::confirm_before_interrupt(app, &confirm_body(provider)) {
            log("已取消：任务确认未放行");
            return Err("已取消：等待当前任务结束后再试".into());
        }
        status::set(app, "正在切换电脑操作提供方…");
        // 远程模式下本地服务未运行，只改本地 profile（回到本地模式后生效）
        if !remote {
            supervisor::stop_child(app);
            *state.origin.lock().unwrap() = None;
            crate::webview::navigate_to_loader(app);
        }
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = backup_profiles(&profiles, stamp)?;

    let mut ok = Vec::new();
    let mut failed = Vec::new();
    for name in &profiles {
        match switch_profile(name, provider) {
            Ok(msg) => {
                log(&format!("{name}：{msg}"));
                ok.push(format!("{name}：{msg}"));
            }
            Err(e) => {
                log(&format!("{name}：失败：{e}"));
                failed.push(format!("{name}：{e}"));
            }
        }
    }

    if restart && !remote {
        status::set(app, "正在启动服务…");
        if let Err(e) = supervisor::start_service(app) {
            status::fail(app, &e);
        }
    }
    if failed.is_empty() {
        Ok(format!(
            "电脑操作提供方已切换为 {spec}。{}。原文件备份在 {}",
            ok.join("；"),
            backup.display()
        ))
    } else {
        Err(format!(
            "部分 profile 切换失败：{}。成功的：{}。原文件备份在 {}",
            failed.join("；"),
            if ok.is_empty() { "无".to_string() } else { ok.join("；") },
            backup.display()
        ))
    }
}

/// 运行时升级后把官方插件对齐到新的 dsh 版本（只动已切换的 profile；尽力而为，
/// 不阻断升级——对齐失败时 dsh 会按旧版本继续加载或给出兼容性警告）。
pub fn repin_after_upgrade(version: &str) {
    for name in target_profiles() {
        if profile_switch_state(&name) == SwitchedState::NotSwitched {
            continue;
        }
        let spec = format!("{NATIVE_PLUGIN}@{version}");
        let result = install::ensure_pnpm_available().and_then(|_| official_plugin_cmd(&name, "add", &spec));
        match result {
            Ok(()) => log(&format!("{name}：已随运行时升级对齐 {spec}")),
            Err(e) => log(&format!("{name}：[warn] 对齐 {spec} 未完成：{e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 仿真实 cordis.patch.yml 的形态：文件头注释 + 按 id 覆盖 + insert 列表 + 尾部条目。
    const USER_PATCH: &str = "# Your patch layer for this dsh profile, applied after every bundle layer:\n\
                              # a top-level YAML array of loader patch entries.\n\
                              - id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: system\n\
                              - insert:\n    - id: preset-architect\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: architect\n\
                              - id: session-log-deepseek\n  name: \"@deepseek-ai/dsh-session-log-deepseek\"\n  config:\n    enabled: false\n";

    #[test]
    fn upsert_then_remove_restores_original_byte_for_byte() {
        let with_block = upsert_block(USER_PATCH);
        assert!(has_block(&with_block));
        assert!(with_block.starts_with(USER_PATCH.trim_end_matches('\n')), "用户内容必须原样保留在块之前");
        // 追加块以空行与用户内容隔开
        assert!(with_block[USER_PATCH.len()..].starts_with('\n'));
        assert_eq!(remove_block(&with_block), USER_PATCH);
        // CRLF 文件同样往返，且块跟随原有换行风格
        let crlf = USER_PATCH.replace('\n', "\r\n");
        let with_block = upsert_block(&crlf);
        assert!(has_block(&with_block));
        assert!(!with_block.replace("\r\n", "").contains('\n'), "CRLF 文件不得混入裸 LF");
        assert_eq!(remove_block(&with_block), crlf);
    }

    #[test]
    fn upsert_is_idempotent_and_replaces_a_stale_block() {
        let once = upsert_block(USER_PATCH);
        assert_eq!(upsert_block(&once), once, "重复执行不得产生第二个块");
        // 旧块被改动过（例如用户手改了包名）也原位替换，不留残片
        let stale = once.replace("disabled: true", "disabled: false");
        assert_eq!(upsert_block(&stale), once);
        assert_eq!(once.matches(BEGIN).count(), 1);
        assert_eq!(once.matches(END).count(), 1);
    }

    #[test]
    fn upsert_handles_empty_and_unterminated_files() {
        let empty = upsert_block("");
        assert!(has_block(&empty));
        assert!(remove_block(&empty).is_empty());
        let unterminated = " - id: ui-theme\n   name: \"x\"";
        let with_block = upsert_block(unterminated);
        assert!(with_block.starts_with(" - id: ui-theme\n   name: \"x\"\n\n"), "先补齐行尾再空行隔开");
        assert_eq!(remove_block(&with_block), " - id: ui-theme\n   name: \"x\"\n");
    }

    #[test]
    fn block_is_a_trailing_yaml_comment_delimited_array_continuation() {
        let with_block = upsert_block(USER_PATCH);
        let block = &with_block[USER_PATCH.len()..];
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], BEGIN);
        assert_eq!(lines.last().copied(), Some(END));
        assert!(block.ends_with('\n'));
        assert!(lines[2..lines.len() - 1].join("\n").contains(NATIVE_PLUGIN));
    }

    #[test]
    fn target_profiles_selects_only_cua_bundle_profiles() {
        let dir = std::env::temp_dir().join(format!("dsh-cua-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mk = |name: &str, bundles: &str| {
            let p = dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("package.json"), format!("{{\"dsh\":{{\"profile\":{{\"bundles\":{bundles}}}}}}}")).unwrap();
        };
        mk("web", "[\"@deepseek-ai/dsh-base\",\"@deepseek-ai/dsh-cua-bundle\"]");
        mk("plain", "[\"@deepseek-ai/dsh-base\"]");
        mk("nomani", "[]");
        let _ = std::fs::create_dir_all(dir.join("broken")).unwrap();
        assert_eq!(target_profiles_under(&dir), vec!["web".to_string()]);
        mk("zzz", "[\"@deepseek-ai/dsh-cua-bundle\"]");
        assert_eq!(target_profiles_under(&dir), vec!["web".to_string(), "zzz".to_string()], "按名排序");
        assert!(target_profiles_under(&dir.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_names_are_strict() {
        assert_eq!(Provider::parse("cua-driver-native"), Some(Provider::CuaDriverNative));
        assert_eq!(Provider::parse("cua-windows"), Some(Provider::CuaWindows));
        assert_eq!(Provider::parse("cua-driver"), None);
        assert_eq!(Provider::parse(""), None);
    }

    /// 覆盖层已引用官方插件但没有托管标记（别的工具抹掉了注释，或用户手加的条目）：
    /// 不得再追加一份——重复的同 id 条目会让 dsh 加载器拒绝整层覆盖。
    #[test]
    fn never_duplicates_an_unmanaged_reference() {
        let hand_written = format!(
            "{USER_PATCH}- insert:\n    - id: mine\n      name: '{NATIVE_PLUGIN}'\n"
        );
        assert_eq!(switched_state(&hand_written), SwitchedState::Unmanaged);
        assert_eq!(upsert_block(&hand_written), hand_written, "不得改动非本命令写入的条目");
        assert!(!has_block(&hand_written));
        assert_eq!(switched_state(USER_PATCH), SwitchedState::NotSwitched);
        assert_eq!(switched_state(&upsert_block(USER_PATCH)), SwitchedState::Managed);
    }

    /// 对真实覆盖层的副本做一次往返（默认忽略；设 DSH_TEST_CUA_PATCH 指向 cordis.patch.yml
    /// 的副本路径后 `cargo test -- --ignored` 运行）：追加后原内容逐字节不动、只在末尾多出
    /// 托管块，移除后逐字节还原。结果另存为 `<副本>.with-block` 供人工比对。
    #[test]
    #[ignore = "需要 DSH_TEST_CUA_PATCH 指向真实 cordis.patch.yml 的副本路径"]
    fn roundtrip_on_real_patch_copy() {
        let path = std::env::var("DSH_TEST_CUA_PATCH").expect("DSH_TEST_CUA_PATCH");
        let original = std::fs::read_to_string(&path).unwrap();
        let with_block = upsert_block(&original);
        assert!(with_block.len() > original.len());
        assert!(with_block.starts_with(original.trim_end_matches(['\n', '\r'])), "原内容必须原样保留");
        assert_eq!(remove_block(&with_block), original, "移除后必须逐字节还原");
        assert_eq!(upsert_block(&with_block), with_block, "对真实文件重复执行必须幂等");
        std::fs::write(format!("{path}.with-block"), &with_block).unwrap();
        println!(
            "真实覆盖层往返通过：原 {} 字节 → 追加后 {} 字节（多出 {} 字节），还原一致",
            original.len(),
            with_block.len(),
            with_block.len() - original.len()
        );
    }

    /// run_logged 超时必须终止整棵进程树并返回错误，而不是无限等待。
    /// isolated_case 把运行时根与日志重定向进临时目录，不碰真实应用数据。
    #[cfg(windows)]
    #[test]
    fn run_logged_times_out_a_hanging_command() {
        let Some(_) = runtime::tests::isolated_case("cua_provider::tests::run_logged_times_out_a_hanging_command", |_| {}) else {
            return;
        };
        let mut c = Command::new("cmd");
        c.args(["/C", "ping -n 60 127.0.0.1"]);
        let started = Instant::now();
        let err = run_logged(&mut c, Duration::from_millis(800)).unwrap_err();
        assert!(err.contains("已终止"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(20), "超时后应及时返回");
    }

    /// 只有「文件访问被拒/被占用」才值得重试，且**必须看完整 stderr**：2026-12-01 实机
    /// 只拿末尾 3 行判定，EPERM 在首行没被看到，重试从未触发。
    #[test]
    fn only_access_errors_are_retried_and_detection_needs_the_full_text() {
        let full = "Error: EPERM: operation not permitted, open 'C:\\x\\package.json.lock'\n\
                    \x20   at Object.writeFileSync (node:fs)\n  errno: -4048,\n  code: 'EPERM',\n\
                    \x20 syscall: 'open',\n  path: 'C:\\\\x\\\\package.json.lock'\n}\nNode.js v24.19.0\n";
        assert!(is_transient_access_error(full));
        assert!(is_transient_access_error("npm error code EBUSY\nresource busy"));
        assert!(!is_transient_access_error("npm error code E404\nNot found"));
        assert!(!is_transient_access_error(""));
        // 摘要以报错行打头，EPERM 字样一眼可见
        let s = summary_of(full);
        assert!(s.starts_with("Error: EPERM: operation not permitted"), "{s}");
        assert!(s.contains("code: 'EPERM'"), "{s}");
    }

    /// 摘要：有报错行取报错行前 3 条；没有则取末尾 3 行并保持原顺序；超长截断。
    #[test]
    fn summary_prefers_error_lines_then_falls_back_to_the_tail() {
        assert_eq!(summary_of("a\n\nb\n   \nc\n"), "a | b | c");
        assert_eq!(summary_of("1\n2\n3\n4\n5\n"), "3 | 4 | 5");
        assert_eq!(summary_of(""), "");
        let npm = "npm warn deprecated\nnpm error code EPERM\nnpm error syscall open\nnpm error path C:\\x\nnpm error errno EPERM\n";
        assert_eq!(summary_of(npm), "npm error code EPERM | npm error syscall open | npm error path C:\\x");
        assert!(summary_of(&"x".repeat(1000)).chars().count() <= 401);
    }

    /// 子进程以「访问被拒」失败时，Outcome 要如实标出 access_refused（判定看全文）。
    #[cfg(windows)]
    #[test]
    fn run_logged_flags_an_access_refused_failure() {
        let Some(_) = runtime::tests::isolated_case("cua_provider::tests::run_logged_flags_an_access_refused_failure", |_| {}) else {
            return;
        };
        let mut c = Command::new("cmd");
        c.args(["/C", "echo Error: EPERM: operation not permitted, open 'x.lock' 1>&2 & echo } 1>&2 & exit /b 1"]);
        let o = run_logged(&mut c, Duration::from_secs(20)).unwrap();
        assert!(!o.success);
        assert!(o.access_refused, "{:?}", o.stderr_tail);
        assert!(o.stderr_tail.starts_with("Error: EPERM"), "{:?}", o.stderr_tail);
        // 普通失败不算访问被拒
        let mut c = Command::new("cmd");
        c.args(["/C", "echo no such package 1>&2 & exit /b 1"]);
        let o = run_logged(&mut c, Duration::from_secs(20)).unwrap();
        assert!(!o.success && !o.access_refused, "{:?}", o.stderr_tail);
    }

    /// 还原文案必须写明后果（上游没发布后端，还原后不可用），不能读起来像「修回去」。
    #[test]
    fn confirm_body_states_consequences() {
        let native = confirm_body(Provider::CuaDriverNative);
        assert!(native.contains("Cua Driver") && native.contains("中断"), "{native}");
        let back = confirm_body(Provider::CuaWindows);
        assert!(back.contains("还原") && back.contains("不可用") && back.contains("中断"), "{back}");
    }
}
