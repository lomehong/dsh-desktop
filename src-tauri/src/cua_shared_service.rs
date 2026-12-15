//! 官方 Windows helper 的共享桌面服务托管（提权宿主适配）。
//!
//! 为什么需要（2026-12-02 真机故障：插件页「无法连接自动电脑操作的后端：NATIVE_IO:
//! Writing a helper request failed」，helper 日志每次都是 `A native hello is required`）：
//! 官方 `dsh-cua-windows.exe` 分两种进程——`--serve` 启动器（由插件拉起，与 dsh 服务同
//! 权限）和 `--shared-server` 共享桌面服务。启动器连不上管道时经 Explorer 拉起共享服务
//! （上游注释：让它落在宿主的 kill-on-close 作业之外），于是共享服务永远是未提权的。
//! 启动器连接用的是 `NamedPipeClientStream(..., CurrentUserOnly)`：.NET 在连接成功后比较
//! 「管道所有者」与「自己令牌的默认所有者」，不等就抛 `UnauthorizedAccessException`
//! （Could not connect to the pipe because it was not owned by the current user）并关掉连接。
//! Windows 给提权的管理员令牌选的默认所有者是 `BUILTIN\Administrators`，未提权的是用户
//! 本人（本机实测：提权的应用建的目录所有者是 Administrators，Explorer 启动的共享服务写
//! 的日志所有者是用户）。所以 dsh 服务提权运行时（这台机器上的运行方式），启动器连上
//! 共享服务即被自己这一侧的校验拒绝，共享服务只读到 EOF。上游的设计前提是宿主未提权；
//! 这个 helper 官方从未发布过，提权宿主这条路没人走过。
//!
//! 修法：不碰官方件——本应用提权运行时，壳直接用官方 exe 的官方 `--shared-server` 模式把
//! 共享服务拉起来（与启动器自己拉它时同一组参数），共享服务与宿主同为提权、所有者一致；
//! 启动器发现管道已在就不再走 Explorer。未提权运行时不介入，官方流程原样有效（2026-12-02
//! 用官方插件源码在未提权下跑通完整握手验证过）。
//!
//! 2026-12-06：dsh 0.2.3-alpha.4 起上游改了这条校验（`FrameworkIpc.RequireCurrentUser` 比较
//! 用户 SID，不再比较令牌所有者），上面这个根因已不复存在；而且 npm 包自带官方 helper，那种
//! 运行时不写 `helperPath`（见 cua_provider），这里就没有要托管的对象。本模块只在「本应用
//! 提权运行」且「有 profile 经 `helperPath` 接入本机构建的 helper」（0.2.3-alpha.3 及更早的
//! 运行时）时才介入。
//!
//! 2026-12-12：dsh 0.3.0-alpha.1 起上游把共享服务改成由启动器直接作子进程启动
//! （`Process.Start`，同一个 exe、同一组参数，不再经 Explorer），共享服务与 dsh 宿主同权限——
//! 提权宿主下它也是提权的，连「管理员窗口只能截图」这条官方限制也不再有；进程落在宿主的
//! 进程树里，壳的 kill-on-close 作业会连带收走。管道校验（比较用户 SID）与命令行参数没变。
//!
//! 同日（v0.1.97）：alpha.4 那份经 Explorer 拉起的共享服务在 dsh 服务停了之后还会留约 10 分钟，
//! 而 helper 就住在 npm 的运行时树里——壳升级运行时只停了 dsh 服务，npm 改写这棵树时报
//! `EBUSY`。所以多了一个不依赖托管关系的 `stop_under_dir`：改写运行时目录之前，把从这棵
//! 树里跑起来的 helper（启动器与共享服务）都停掉并等它们退出。
//!
//! 2026-12-13（dsh 0.3.0-rc.1）：上游把共享服务生命周期改为**命名 kill-on-close 作业持有**
//! （`SharedJob.cs`）：启动器建作业（安全描述符按用户授权），把作业句柄复制给 `--host-pid`
//! 指的宿主进程（dsh 服务），共享服务以 `CREATE_BREAKAWAY_FROM_JOB` 脱离宿主自己的作业、加入
//! 命名作业；连接完成后启动器的句柄即释放，唯一持有者是宿主进程——宿主退出、最后一份句柄
//! 关闭，服务自动结束。alpha.1 的「随宿主进程树走」和 alpha.4 的「Explorer 拉起、留 10 分钟」
//! 都被取代，「服务残留锁住 npm 改写目录」的场景自愈：`stop_under_dir` 退居保险（正常情况下
//! 它在 rc.1 运行时上找不到任何东西）。
//!
//! 2026-12-15（dsh 0.3.0-rc.2）：上游把 cua 组合包移出运行时依赖（profile 不再经组合包接线），
//! 壳把组合包的条目接管进托管块（见 cua_provider.rs 的 standalone_helper_rows）。本模块的托管
//! 逻辑只属于 alpha.3 及更早的本机 helper 路线，rc.2 下不触发；`stop_under_dir` 仍是改写运行时
//! 目录前的兜底（找不到东西就什么都不做）。
//!
//! 生命周期：每轮启动服务前对齐一次（在位的 helper 各一份）；守护线程每 tick 检查退出并
//! 重拉；离开官方 Windows 后端、helper 换版本、清理旧版本、应用退出时收掉。进程加入壳的
//! kill-on-close 作业（job.rs），壳没了它跟着没。
//!
//! 已知边界（官方设计所限）：同一个 helper 在一个登录会话里只有一份共享服务，提权与未提权
//! 的 dsh 宿主不能同时用它——壳托管的是提权那份，未提权宿主的启动器会被管道 ACL 拒绝。
#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, FindNextFileW, WIN32_FIND_DATAW};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use crate::runtime;

    /// 与 cua_provider::log 同一个前缀；测试里打到 stderr，不往用户的应用日志里写。
    fn log(msg: &str) {
        if cfg!(test) {
            eprintln!("[cua-provider] {msg}");
        } else {
            crate::cua_provider::log(msg);
        }
    }

    /// 等共享服务把管道建好的上限（.NET 进程冷启动实测 0.3 秒内建好，给足余量）。
    const READY_TIMEOUT: Duration = Duration::from_secs(15);
    /// 管道出现后再确认进程仍在：共享服务是先占互斥量再建管道，别的共享服务占着互斥量时
    /// 我们这个进程会在启动初期（已看到管道之后）静默退出，等一下才能分清是谁建的管道。
    const SETTLE: Duration = Duration::from_secs(1);
    /// 官方插件把 `connectTimeoutMs` 传给共享服务当「空闲多久退出」；启动器自己拉服务时
    /// 传的是插件配置的 600000 毫秒。壳托管时不让它在两次使用之间退出——它一退，启动器
    /// 下一次就会经 Explorer 拉起一个未提权的（又回到被拒绝的老路）——所以传 int 上限。
    pub(super) const CONNECT_TIMEOUT_MS: &str = "2147483647";
    /// 官方插件的默认 `graceMs`。
    pub(super) const GRACE_MS: &str = "60000";
    /// 同一个 helper 连续没起来这么多次后，本轮不再重试（下次启动服务时重新计）。
    const FAILURE_CAP: u32 = 3;
    /// 活满这么久才算站稳，清零连续失败计数。
    const STEADY_AFTER: Duration = Duration::from_secs(60);

    /// 官方 `SharedRuntime.PipeName`：`dsh-cua-<sha256(user:session)>-<运行时键>`。运行时键是
    /// exe 字节的 SHA-256；前半段（用户 SID、会话号）由服务自己取，壳只认前缀与后缀。
    const PIPE_PREFIX: &str = "dsh-cua-";

    pub(super) struct Service {
        pub(super) digest: String,
        pub(super) child: Child,
        started: Instant,
    }

    pub(super) struct Track {
        pub(super) exe: PathBuf,
        pub(super) service: Option<Service>,
        /// 连续没起来的次数（启动失败，或启动后没站稳就退出）
        failures: u32,
        /// 达到上限后只提醒一次
        quiet: bool,
    }

    static TRACKS: OnceLock<Mutex<HashMap<String, Track>>> = OnceLock::new();
    /// 是否有在托管的共享服务：守护线程据此空转，不每 3 秒去读 profile 文件。
    pub(super) static ANY_TRACKED: AtomicBool = AtomicBool::new(false);

    fn tracks() -> &'static Mutex<HashMap<String, Track>> {
        TRACKS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn lock_tracks() -> std::sync::MutexGuard<'static, HashMap<String, Track>> {
        tracks().lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Windows 路径比较：不分大小写、不分斜杠方向（覆盖层里两种写法都可能出现）。
    pub(super) fn key_of(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/").to_lowercase()
    }

    /// 本应用是否提权运行（令牌未经 UAC 过滤）。未提权时官方流程原样有效，壳不介入。
    pub fn shell_is_elevated() -> bool {
        static ELEVATED: OnceLock<bool> = OnceLock::new();
        *ELEVATED.get_or_init(|| unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut returned = 0u32;
            let queried = GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast::<core::ffi::c_void>()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
            .is_ok();
            let _ = CloseHandle(token);
            queried && elevation.TokenIsElevated != 0
        })
    }

    /// 列举命名管道只读不连（连上去本身就占共享服务一个连接名额）。
    pub(super) fn pipe_exists_for(digest: &str) -> bool {
        let suffix = format!("-{digest}");
        unsafe {
            let pattern: Vec<u16> = r"\\.\pipe\*".encode_utf16().chain(std::iter::once(0)).collect();
            let mut data = WIN32_FIND_DATAW::default();
            let Ok(handle) = FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) else {
                return false;
            };
            let mut found = false;
            loop {
                let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
                if pipe_matches(&String::from_utf16_lossy(&data.cFileName[..len]), &suffix) {
                    found = true;
                    break;
                }
                if FindNextFileW(handle, &mut data).is_err() {
                    break;
                }
            }
            let _ = FindClose(handle);
            found
        }
    }

    /// `suffix` 是带连字符的运行时键；空后缀等于「什么都匹配」，直接拒绝。
    pub(super) fn pipe_matches(name: &str, suffix: &str) -> bool {
        !suffix.is_empty() && name.starts_with(PIPE_PREFIX) && name.ends_with(suffix)
    }

    /// 与官方启动器拉共享服务时的参数逐字一致（`SharedRuntime.Connect` 里的格式串）：
    /// 顺序不能变——按命令行识别「别的共享服务」时也靠这一段。
    pub(super) fn official_args(digest: &str) -> Vec<String> {
        vec![
            "--shared-server".into(),
            "--runtime-key".into(),
            digest.into(),
            "--connect-timeout-ms".into(),
            CONNECT_TIMEOUT_MS.into(),
            "--grace-ms".into(),
            GRACE_MS.into(),
        ]
    }

    enum Start {
        Ready,
        Exited(ExitStatus),
        Timeout,
    }

    fn wait_ready(child: &mut Child, digest: &str) -> Start {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut seen_at = None;
        loop {
            // 先看进程：别的共享服务占着互斥量时管道照样在，但我们这个进程已经在退出
            if let Ok(Some(status)) = child.try_wait() {
                return Start::Exited(status);
            }
            if seen_at.is_none() && pipe_exists_for(digest) {
                seen_at = Some(Instant::now());
            }
            if let Some(at) = seen_at {
                if at.elapsed() >= SETTLE {
                    return Start::Ready;
                }
            } else if Instant::now() >= deadline {
                return Start::Timeout;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_pipe_gone(digest: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while pipe_exists_for(digest) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// 请走占着这个 helper 管道的另一份共享服务，返回请走了几个。它只可能是启动器此前经
    /// Explorer 拉起的未提权实例（提权宿主连不上的那种），或上个壳实例强杀后的遗留——
    /// 留着它，新进程一启动就让出互斥量退出。只动命令行带本 helper 运行时键的
    /// `--shared-server`，不碰 `--serve` 启动器。读别的进程的命令行要走系统自带的
    /// PowerShell（与 supervisor::sweep_orphan_dsh_processes 同一手法），只在这条少见路径上用。
    fn terminate_foreign_shared_servers(digest: &str) -> usize {
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='dsh-cua-windows.exe'\" | \
Where-Object {{ $_.CommandLine -like '*--shared-server --runtime-key {digest}*' }} | \
ForEach-Object {{ Write-Output $_.ProcessId; Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}"
        );
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        match runtime::no_window(&mut cmd).output() {
            Ok(out) if out.status.success() => {
                let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
                let pids: Vec<&str> = stdout.lines().filter(|l| l.trim().parse::<u32>().is_ok()).collect();
                if !pids.is_empty() {
                    log(&format!("已请走占着官方 Windows 后端管道的另一份共享服务（pid {}）", pids.join(", ")));
                }
                pids.len()
            }
            Ok(out) => {
                log(&format!(
                    "[warn] 查找占用官方 Windows 后端管道的共享服务未成功：{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
                0
            }
            Err(e) => {
                log(&format!("[warn] 查找占用官方 Windows 后端管道的共享服务失败：{e}"));
                0
            }
        }
    }

    /// `stop_under_dir` 的 PowerShell 脚本；`__ROOT__` 换成带结尾反斜杠的目录字面量。
    /// 判定放在脚本里做、只往外传 pid——路径经管道回传要过代码页，中文用户名会走样。
    const STOP_UNDER_DIR_SCRIPT: &str = r#"
$root = __ROOT__;
$procs = @(Get-CimInstance Win32_Process -Filter "Name='dsh-cua-windows.exe'" | Where-Object {
    $image = $null
    if ($_.ExecutablePath) { $image = $_.ExecutablePath }
    elseif ($_.CommandLine) { $image = ($_.CommandLine -split ' --', 2)[0].Trim('"') }
    $image -and $image.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase)
});
foreach ($p in $procs) { Write-Output ('stop ' + $p.ProcessId); Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue };
$deadline = (Get-Date).AddSeconds(5)
do {
    $alive = @($procs | Where-Object { $x = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue; $x -and -not $x.HasExited })
    if ($alive.Count -gt 0) { Start-Sleep -Milliseconds 200 }
} while ($alive.Count -gt 0 -and (Get-Date) -lt $deadline)
foreach ($p in $alive) { Write-Output ('alive ' + $p.ProcessId) }
"#;

    /// 上面那段脚本：把 `dir` 换成带结尾反斜杠的单引号字面量（PowerShell 里单引号字符串内
    /// 的单引号写两遍）。结尾的反斜杠让「兄弟目录」不算在内：`node` 之下 ≠ `node-extract`。
    pub(super) fn stop_under_dir_script(dir: &Path) -> String {
        let mut root = dir.to_string_lossy().replace('/', "\\");
        if !root.ends_with('\\') {
            root.push('\\');
        }
        STOP_UNDER_DIR_SCRIPT.replace("__ROOT__", &format!("'{}'", root.replace('\'', "''")))
    }

    /// 停掉从 `dir` 之下（含子孙目录）跑起来的官方 helper 进程——启动器与共享服务都算——并等
    /// 它们退出。返回（停掉的 pid，等完仍没退的 pid）；查询没跑成时两组都是空的。
    ///
    /// 为什么需要（2026-12-12 真机：dsh 0.2.3-alpha.4 → 0.3.0-alpha.1，以管理员身份运行，托盘
    /// 升级两次都失败）：0.2.3-alpha.4 的官方启动器连不上管道时经 Explorer 拉起共享服务，故意
    /// 让它落在宿主的 kill-on-close 作业之外，dsh 服务停了它还在，空闲约 10 分钟才退；而 helper
    /// 就住在 npm 的运行时树里（`node\node_modules\…\dsh-cua-windows\native\bin\win-x64\`）。壳
    /// 升级时只停了 dsh 服务就去让 npm 改写这棵树，npm 把旧目录挪走时撞上正在运行的 exe：
    /// `EBUSY: resource busy or locked, rename`。0.3.0-alpha.1 起共享服务是启动器的子进程、随
    /// 服务树一起走，正常不会留；这里对所有版本兜底——改写运行时之前看一眼，没有就什么都不做。
    ///
    /// 只动「映像路径落在 dir 之下」的进程；读不到映像路径时退用命令行（helper 的命令行是
    /// `"<exe>" --…`，第一个 ` --` 之前就是 exe）。别的目录里的 helper（另一份运行时）不碰。
    pub fn stop_under_dir(dir: &Path, why: &str) -> (Vec<u32>, Vec<u32>) {
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &stop_under_dir_script(dir)]);
        let out = match runtime::no_window(&mut cmd).output() {
            Ok(out) if out.status.success() => out,
            Ok(out) => {
                log(&format!(
                    "[warn] 查找运行时目录下的官方 helper 进程未成功（按没有处理）：{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
                return (Vec::new(), Vec::new());
            }
            Err(e) => {
                log(&format!("[warn] 查找运行时目录下的官方 helper 进程失败（按没有处理）：{e}"));
                return (Vec::new(), Vec::new());
            }
        };
        let (mut stopped, mut alive) = (Vec::new(), Vec::new());
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let (kind, pid) = line.trim().split_once(' ').unwrap_or(("", ""));
            let Ok(pid) = pid.parse::<u32>() else { continue };
            match kind {
                "stop" => stopped.push(pid),
                "alive" => alive.push(pid),
                _ => {}
            }
        }
        if !stopped.is_empty() {
            log(&format!(
                "已停掉从运行时目录跑起来的官方 helper 进程（pid {}）：{why}",
                stopped.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            ));
        }
        if !alive.is_empty() {
            log(&format!(
                "[warn] 运行时目录下的官方 helper 进程没能停下（pid {}）：{why}",
                alive.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            ));
        }
        (stopped, alive)
    }

    fn pump_stderr(stderr: std::process::ChildStderr, tag: String) {
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                log(&format!("共享服务 [{tag}] {line}"));
            }
        });
    }

    /// 用官方 `--shared-server` 模式拉起 `exe` 的共享服务并等到它的管道就位。返回进程与
    /// 运行时键。不查提权：是否介入由调用方（sync）决定；测试直接调它走真实 helper。
    pub fn spawn_shared_service(exe: &Path) -> Result<(Child, String), String> {
        let digest = crate::runtime_manifest::file_sha256_hex(exe)
            .map_err(|e| format!("读取官方 Windows 后端的 helper 失败（{}）：{e}", exe.display()))?;
        if digest.len() != 64 {
            return Err(format!("官方 Windows 后端的 helper 运行时键不是 64 位（{}）", exe.display()));
        }
        // 已有同名管道 = 有别的共享服务在跑：先请走，否则新进程一启动就让出互斥量退出
        if pipe_exists_for(&digest) {
            terminate_foreign_shared_servers(&digest);
            wait_pipe_gone(&digest);
        }
        for attempt in 1..=2 {
            let mut cmd = Command::new(exe);
            cmd.args(official_args(&digest))
                .current_dir(exe.parent().unwrap_or(Path::new(".")))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let mut child = runtime::no_window(&mut cmd)
                .spawn()
                .map_err(|e| format!("启动共享服务失败（{}）：{e}", exe.display()))?;
            crate::job::adopt(child.id());
            if let Some(stderr) = child.stderr.take() {
                pump_stderr(stderr, digest[..12].to_owned());
            }
            match wait_ready(&mut child, &digest) {
                Start::Ready => {
                    log(&format!(
                        "官方 Windows 后端的共享服务已由壳托管启动（pid {}，运行时键 {}…，{}）",
                        child.id(),
                        &digest[..12],
                        exe.display()
                    ));
                    return Ok((child, digest));
                }
                // 官方 SharedRuntime.Serve：互斥量被占就直接返回（退出码 0）
                Start::Exited(status) if status.code() == Some(0) && attempt == 1 => {
                    let gone = terminate_foreign_shared_servers(&digest);
                    if gone == 0 {
                        return Err(format!(
                            "另一个进程占着这个 helper 的共享服务互斥量，但按命令行找不到它（{}）",
                            exe.display()
                        ));
                    }
                    wait_pipe_gone(&digest);
                }
                Start::Exited(status) => {
                    return Err(format!(
                        "共享服务启动后即退出（{status}），详见 {}",
                        exe.parent().unwrap_or(Path::new(".")).join("dsh-cua-windows.log").display()
                    ));
                }
                Start::Timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("共享服务 {} 秒内没有建好管道", READY_TIMEOUT.as_secs()));
                }
            }
        }
        Err(format!("共享服务两次都没能就位（{}）", exe.display()))
    }

    pub(super) fn stop(mut service: Service, why: &str) {
        let pid = service.child.id();
        let _ = service.child.kill();
        let _ = service.child.wait();
        log(&format!(
            "官方 Windows 后端的共享服务已收掉（pid {pid}，运行时键 {}…）：{why}",
            &service.digest[..12]
        ));
    }

    /// 对齐到当前应托管的集合：官方 Windows 后端模式下在位的 helper、且本应用提权运行时
    /// 各一份共享服务；不再需要的收掉，已退出的重拉。返回要告知用户的事项（没起来）。
    pub fn sync() -> Vec<String> {
        let wanted: Vec<PathBuf> = if shell_is_elevated() { crate::cua_provider::helper_exes_in_use() } else { Vec::new() };
        let mut tracks = lock_tracks();
        let stale: Vec<String> = tracks
            .keys()
            .filter(|key| !wanted.iter().any(|p| key_of(p) == **key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(track) = tracks.remove(&key) {
                if let Some(service) = track.service {
                    stop(service, "已离开官方 Windows 后端，或 helper 已不在位");
                }
            }
        }
        for exe in &wanted {
            tracks
                .entry(key_of(exe))
                .or_insert_with(|| Track { exe: exe.clone(), service: None, failures: 0, quiet: false });
        }
        let notes = revive(&mut tracks);
        ANY_TRACKED.store(!tracks.is_empty(), Ordering::SeqCst);
        notes
    }

    /// 把托管中的服务过一遍：还活着就不动，退出了重拉并计一次失败。只看进程、不读 profile
    /// ——对齐（谁该托管）是每次启动服务前 sync 的事；守护线程若也去读 profile，碰上文件
    /// 正被替换的瞬间就会把活着的共享服务当成「不再需要」收掉。
    pub(super) fn revive(tracks: &mut HashMap<String, Track>) -> Vec<String> {
        let mut notes = Vec::new();
        for track in tracks.values_mut() {
            if let Some(service) = track.service.as_mut() {
                match service.child.try_wait() {
                    Ok(None) => {
                        if service.started.elapsed() >= STEADY_AFTER {
                            track.failures = 0;
                        }
                        continue;
                    }
                    Ok(Some(status)) => {
                        log(&format!(
                            "官方 Windows 后端的共享服务已退出（{status}），重新拉起：{}",
                            track.exe.display()
                        ));
                    }
                    Err(e) => log(&format!(
                        "官方 Windows 后端的共享服务状态读不出（{e}），重新拉起：{}",
                        track.exe.display()
                    )),
                }
                track.service = None;
                track.failures += 1;
            }
            if track.failures >= FAILURE_CAP {
                if !track.quiet {
                    log(&format!(
                        "[warn] 官方 Windows 后端的共享服务连续 {} 次没起来，本轮不再重试（重启服务或应用后重新计）：{}",
                        track.failures,
                        track.exe.display()
                    ));
                    notes.push(format!(
                        "官方 Windows 后端的共享桌面服务连续 {} 次没起来，已停止重试；电脑操作此刻不可用，重启服务会重试。详见日志",
                        track.failures
                    ));
                    track.quiet = true;
                }
                continue;
            }
            match spawn_shared_service(&track.exe) {
                Ok((child, digest)) => {
                    track.service = Some(Service { digest, child, started: Instant::now() });
                }
                Err(e) => {
                    track.failures += 1;
                    log(&format!("[warn] 官方 Windows 后端的共享服务没有起来：{e}"));
                    notes.push(format!(
                        "官方 Windows 后端的共享桌面服务没有起来：{e}。本应用以管理员身份运行时由应用托管启动它，\
                         此刻插件页会报无法连接后端；重启服务会重试"
                    ));
                }
            }
        }
        notes
    }
}

/// 对齐托管的共享服务（见模块文档）。返回要告知用户的事项。
#[cfg(windows)]
pub fn sync() -> Vec<String> {
    imp::sync()
}

/// 守护线程每 tick 调用：托管中的共享服务退了就重拉；没在托管时是空转。返回要告知用户的
/// 事项（连续没起来）。
#[cfg(windows)]
pub fn keep() -> Vec<String> {
    if !imp::ANY_TRACKED.load(std::sync::atomic::Ordering::SeqCst) {
        return Vec::new();
    }
    let mut tracks = imp::lock_tracks();
    let notes = imp::revive(&mut tracks);
    imp::ANY_TRACKED.store(!tracks.is_empty(), std::sync::atomic::Ordering::SeqCst);
    notes
}

/// 应用退出：收掉全部托管中的共享服务。
#[cfg(windows)]
pub fn stop_all() {
    let mut tracks = imp::lock_tracks();
    for (_, track) in tracks.drain() {
        if let Some(service) = track.service {
            imp::stop(service, "应用退出");
        }
    }
    imp::ANY_TRACKED.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// `dir` 下的 helper 若还在托管，先停掉——否则 exe 被占用，旧版本目录删不掉。
#[cfg(windows)]
pub fn stop_under(dir: &std::path::Path) {
    let prefix = format!("{}/", dir.to_string_lossy().replace('\\', "/").to_lowercase());
    let mut tracks = imp::lock_tracks();
    let keys: Vec<String> = tracks
        .iter()
        .filter(|(_, track)| imp::key_of(&track.exe).starts_with(&prefix))
        .map(|(key, _)| key.clone())
        .collect();
    for key in keys {
        if let Some(track) = tracks.remove(&key) {
            if let Some(service) = track.service {
                imp::stop(service, "旧版本 helper 已不再被引用");
            }
        }
    }
    imp::ANY_TRACKED.store(!tracks.is_empty(), std::sync::atomic::Ordering::SeqCst);
}

/// 本应用是否提权运行（未提权时不托管，官方流程原样有效）。
#[cfg(windows)]
pub fn shell_is_elevated() -> bool {
    imp::shell_is_elevated()
}

#[cfg(not(windows))]
pub fn sync() -> Vec<String> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn keep() -> Vec<String> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn stop_all() {}

#[cfg(not(windows))]
pub fn stop_under(_dir: &std::path::Path) {}

/// 停掉 `dir` 之下跑起来的官方 helper 进程并等它们退出（见 imp::stop_under_dir）。
/// 返回（停掉的 pid，等完仍没退的 pid）。
#[cfg(windows)]
pub fn stop_under_dir(dir: &std::path::Path, why: &str) -> (Vec<u32>, Vec<u32>) {
    imp::stop_under_dir(dir, why)
}

#[cfg(not(windows))]
pub fn stop_under_dir(_dir: &std::path::Path, _why: &str) -> (Vec<u32>, Vec<u32>) {
    (Vec::new(), Vec::new())
}

#[cfg(not(windows))]
pub fn shell_is_elevated() -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::*;
    use std::path::Path;

    /// 管道名只在「前缀对 + 后缀是本 helper 的运行时键」时算命中：另一个 helper 版本、
    /// 多一位少一位、别的程序的管道都不行。空后缀等于全匹配，必须拒绝。
    #[test]
    fn pipe_name_matches_only_this_helper() {
        let digest = "2c607559a29a506e18463b9c082f577038d55e00ead4f525e6db002830258dd1";
        let suffix = format!("-{digest}");
        let scope = "dsh-cua-3491dbeaec67db02a738306897d781279cc0d4577cf65eb215de5885cd5fb9fa";
        assert!(pipe_matches(&format!("{scope}-{digest}"), &suffix));
        assert!(pipe_matches(&format!("dsh-cua-{digest}"), &suffix));
        assert!(!pipe_matches(
            &format!("{scope}-2b5743985c26426de1656ac7982bcb5500fa1cbec376fc4490b7f7118e1085da"),
            &suffix
        ));
        assert!(!pipe_matches(&format!("{scope}-{digest}0"), &suffix));
        assert!(!pipe_matches(&format!("{scope}-{}", &digest[..63]), &suffix));
        assert!(!pipe_matches(&format!("other-{scope}-{digest}"), &suffix));
        assert!(!pipe_matches(scope, ""));
        assert!(!pipe_matches(&format!("{scope}-{digest}"), ""));
    }

    /// 参数必须与官方启动器拉共享服务时逐字一致（含顺序）。
    #[test]
    fn official_args_mirror_the_official_launcher() {
        assert_eq!(
            official_args("abc"),
            vec!["--shared-server", "--runtime-key", "abc", "--connect-timeout-ms", CONNECT_TIMEOUT_MS, "--grace-ms", GRACE_MS]
        );
        // int 上限（CancelAfter 收得下），不是 -1：命令行解析会把 -1 当成选项名
        assert_eq!(CONNECT_TIMEOUT_MS.parse::<i32>().unwrap(), i32::MAX);
        assert_eq!(GRACE_MS, "60000");
    }

    /// 列举管道本身要不出事；一个不存在的运行时键必须查不到。
    #[test]
    fn pipe_listing_sees_no_such_helper() {
        assert!(!pipe_exists_for(&"0".repeat(64)));
    }

    #[test]
    fn elevation_probe_answers_without_panicking() {
        // 单测进程通常未提权；断言的只是「问得出结果」，不是具体值
        let _ = shell_is_elevated();
    }

    /// 路径键不分大小写与斜杠方向。
    #[test]
    fn path_key_ignores_case_and_slashes() {
        assert_eq!(key_of(Path::new(r"C:\A\b\X.exe")), key_of(Path::new("c:/a/B/x.exe")));
    }

    /// 脚本里的目录字面量：正斜杠归一成反斜杠、补结尾反斜杠（兄弟目录不算在内）、单引号写两遍。
    #[test]
    fn stop_under_dir_script_quotes_the_root() {
        let s = stop_under_dir_script(Path::new("C:/a/b/node"));
        assert!(s.contains("$root = 'C:\\a\\b\\node\\';"), "{s}");
        let s = stop_under_dir_script(Path::new(r"C:\it's\node\"));
        assert!(s.contains("$root = 'C:\\it''s\\node\\';"), "{s}");
        assert!(s.contains("Name='dsh-cua-windows.exe'"), "{s}");
    }

    /// 真停进程的端到端核对，默认跳过：拿系统自带的 ping.exe 冒名成 dsh-cua-windows.exe，一份放在
    /// `node\` 之下（该停），一份放在前缀相同的兄弟目录 `node-other\`（不该停），都跑起来后调用。
    /// `cargo test stop_under_dir_stops_only_processes_from_that_tree -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn stop_under_dir_stops_only_processes_from_that_tree() {
        use std::process::{Command, Stdio};
        use std::time::Duration;

        let base = std::env::temp_dir().join(format!("dsh-desktop-stop-under-dir-{}", std::process::id()));
        let inside = base.join("node/node_modules/x/native/bin/win-x64/dsh-cua-windows.exe");
        let beside = base.join("node-other/dsh-cua-windows.exe");
        let ping = std::env::var("SystemRoot").map(|r| Path::new(&r).join("System32").join("ping.exe")).unwrap();
        for exe in [&inside, &beside] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::copy(&ping, exe).unwrap();
        }
        let mut spawn = |exe: &Path| {
            let mut c = Command::new(exe);
            c.args(["-n", "60", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            crate::runtime::no_window(&mut c).spawn().expect("冒名进程应能启动")
        };
        let (mut a, mut b) = (spawn(&inside), spawn(&beside));
        std::thread::sleep(Duration::from_millis(800));
        assert!(a.try_wait().unwrap().is_none() && b.try_wait().unwrap().is_none(), "冒名进程应都在运行");

        let (stopped, alive) = stop_under_dir(&base.join("node"), "单测");

        assert_eq!(stopped, vec![a.id()], "只停 node 之下的那个");
        assert!(alive.is_empty(), "停掉的进程应已退出：{alive:?}");
        let status = a.wait().expect("等待被停的进程失败");
        assert!(!matches!(status.code(), Some(0)), "应是被动停掉的：{status}");
        assert!(b.try_wait().unwrap().is_none(), "兄弟目录里的那个不该被动");
        b.kill().unwrap();
        b.wait().unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 真实官方 helper 的全流程，默认跳过（本机得有 helper）：
    /// `DSH_TEST_CUA_HELPER=<exe路径> cargo test shared_service_real_helper -- --ignored --nocapture`
    /// `DSH_TEST_CUA_HOLD_SECS=<秒>` 让它在就位后停一会儿，便于在外面跑握手。
    #[test]
    #[ignore]
    fn shared_service_real_helper() {
        let Ok(exe) = std::env::var("DSH_TEST_CUA_HELPER") else { return };
        let (mut child, digest) = spawn_shared_service(Path::new(&exe)).expect("shared service should start");
        assert_eq!(digest.len(), 64);
        assert!(pipe_exists_for(&digest));
        assert!(child.try_wait().unwrap().is_none());
        let hold: u64 = std::env::var("DSH_TEST_CUA_HOLD_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        if hold > 0 {
            std::thread::sleep(std::time::Duration::from_secs(hold));
            assert!(child.try_wait().unwrap().is_none(), "service exited during hold");
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pipe_exists_for(&digest) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!pipe_exists_for(&digest), "pipe should vanish with the service");
    }
}
