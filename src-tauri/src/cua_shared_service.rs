//! 官方电脑操作 helper 进程的定点停用（改写运行时目录前用）。
//!
//! 历史（完整脉络见 cua_provider.rs 与记忆）：alpha.3 及更早的本机 helper 路线曾需要壳托管
//! 一份提权的共享桌面服务（v0.1.94）；alpha.4 起官方流程原样可用、rc.1 起共享服务由命名
//! kill-on-close 作业持有（宿主退出服务自灭）——托管机器已随 v0.1.102 删除。剩下的唯一
//! 用途：npm 改写运行时目录（升级 / 重装 Node）之前，把从这棵树里跑起来的官方 helper 进程
//! 停掉——0.2.3-alpha.4 的共享服务经 Explorer 拉起、故意落在宿主的 kill-on-close 作业之外，
//! dsh 服务停了它还留约 10 分钟，而 helper 的 exe 就住在 npm 要改写的目录里（2026-12-12
//! 真机：以管理员身份升级到 0.3.0-alpha.1 连报两次 `EBUSY: resource busy or locked,
//! rename '…\dsh\node_modules\@deepseek-ai\dsh-cua-windows\native\bin\win-x64'`）。rc.1 起
//! 该场景自愈，这里对所有版本兜底——改写之前看一眼，没有就什么都不做。

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use std::process::Command;

    use crate::runtime;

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

    fn log(msg: &str) {
        if cfg!(test) {
            eprintln!("[cua-provider] {msg}");
        } else {
            crate::cua_provider::log(msg);
        }
    }
}

/// 停掉 `dir` 之下跑起来的官方 helper 进程并等它们退出。返回（停掉的 pid，等完仍没退的 pid）。
#[cfg(windows)]
pub fn stop_under_dir(dir: &std::path::Path, why: &str) -> (Vec<u32>, Vec<u32>) {
    imp::stop_under_dir(dir, why)
}

#[cfg(not(windows))]
pub fn stop_under_dir(_dir: &std::path::Path, _why: &str) -> (Vec<u32>, Vec<u32>) {
    (Vec::new(), Vec::new())
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::stop_under_dir_script;
    use std::path::Path;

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
        let spawn = |exe: &Path| {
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

        let (stopped, alive) = super::stop_under_dir(&base.join("node"), "单测");

        assert_eq!(stopped, vec![a.id()], "只停 node 之下的那个");
        assert!(alive.is_empty(), "停掉的进程应已退出：{alive:?}");
        let status = a.wait().expect("等待被停的进程失败");
        assert!(!matches!(status.code(), Some(0)), "应是被动停掉的：{status}");
        assert!(b.try_wait().unwrap().is_none(), "兄弟目录里的那个不该被动");
        b.kill().unwrap();
        b.wait().unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
