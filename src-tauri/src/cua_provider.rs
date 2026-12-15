//! Windows 电脑操作：托管块的 rc.2 接管迁移（v0.1.101，2026-12-15）。
//!
//! 历史（完整脉络见记忆与 git）：
//!  - v0.1.94（2026-12-01）：cua 组合包启用的 `cua-windows` 需要 `dsh-cua-windows.exe`，上游
//!    从未发布过它——壳提供 `--cua-provider` 与托盘切换：① 官方源码在本机构建 helper 经
//!    `helperPath` 接入；② 换 Cua Driver 提供方。本模块当年有整套切换/构建/托管机器。
//!  - v0.1.95（12-06）：0.2.3-alpha.4 起 npm 包自带官方 helper——不构建、不写 `helperPath`、
//!    不托管共享服务（alpha.3 的提权托管见 cua_shared_service.rs）。
//!  - v0.1.101（12-15）：0.3.0-rc.2 起**上游把组合包移出运行时依赖**（`dsh.profile.bundles`
//!    不再能引用它；上游 RETIRED_BUNDLES 也不含它，不会自动清 profile 里的引用）。rc.2 的
//!    `cua-windows` 插件 inject `computerUse`（注册器服务），组合里没有注册器它就加载不起来。
//!
//! 现在本模块只做一件事：启动自检把托管块改写成**自足的全条目形态**（组合包当年插入的
//! 条目由块直接携带），并把 profile 清单里的失效引用摘除。此后托管块不需要壳再对齐——
//! `cua-windows` 包仍由运行时树携带（dsh-cua-mcp 依赖它），版本随运行时走。切换/构建/托管
//! 机器已删除：官方流程完全不需要壳参与。托盘的「电脑操作」菜单组与 `--cua-provider`
//! 命令行入口一并移除（v0.1.102）。
//!
//! 判定「组合包已移除」（bundle_retired）要两个证据同时在场：组合包 patch 不在位 + 注册器
//! 包 `dsh-computer-use` 在位——单测的隔离运行时通常两个都没有，不能算「已移除」。
//!
//! 插件页的开关会原位改写覆盖层里的 `disabled`（dsh-plugin-manager `writePluginEnabled`）。
//! 启动自检因此**不得**按标准块把 `disabled` 改回去（2026-12-02 用户手动打开后被悄悄撤销，
//! 即如此）——用户改过的开关一律原样保留并告知。
//!
//! 托管块首尾标记里的「本段由 --cua-provider 管理」是历史文案：标记被既有 profile 逐字引用，
//! 不能改，改了旧块就识别不到了。

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::runtime;

/// 组合包：`dsh.profile.bundles` 里引用它的 profile 才涉及接管迁移。
const CUA_BUNDLE: &str = "@deepseek-ai/dsh-cua-bundle";
/// 组合包内的共享权限界面（`@deepseek-ai/dsh-cua` 的客户端）：提供 cuaInputPreference /
/// cuaPreviewPreference / cuaAnimationPreference 三个服务，是 cua-windows / app-cast /
/// cua-animations 的 inject 依赖，接管时必须与提供方同块携带。
const SHARED_UI_PLUGIN: &str = "@deepseek-ai/dsh-cua";
/// 组合包的 Windows 后端条目（托管块接管的主体）。
const WINDOWS_PLUGIN: &str = "@deepseek-ai/dsh-cua-windows";
/// rc.2 起的电脑操作提供方注册器：组合包删除后，提供方插件（inject `computerUse`）靠它加载。
const COMPUTER_USE_PLUGIN: &str = "@deepseek-ai/dsh-computer-use";
/// 官方 Cua Driver 提供方（历史提供方）：`managed_kind` 与防重复追加的判定仍按它识别
/// 遗留的 Driver 块（refresh 对这种块不插手）。
const NATIVE_PLUGIN: &str = "@deepseek-ai/dsh-experimental-computer-use-cua-driver-native";
/// 托管块首尾标记。块以一个空行开头、以换行结尾。标记文本是历史文案（「--cua-provider」
/// 入口已删除）：既有 profile 逐字引用它，改了旧块就识别不到。
const BEGIN: &str =
    "# >>> dsh-desktop: windows-computer-use begin（本段由 --cua-provider 管理，勿手改）>>>";
const END: &str = "# <<< dsh-desktop: windows-computer-use end <<<";

/// 一个 profile 的覆盖层相对电脑操作的状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayMode {
    /// 没有托管块，也没引用官方 Cua Driver 插件。
    Default,
    /// 托管块：官方 Cua Driver 提供方（历史写法，refresh 不插手）。
    Driver,
    /// 托管块：官方 Windows 后端（接管后含注册器 + 全部原组合包条目）。
    Helper,
    /// 没有托管块但引用了官方 Cua Driver 插件（非壳写入）——只读不写。
    Unmanaged,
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

/// 两个标记之间的块正文（不含标记，也不含紧跟 BEGIN 的那个换行）。解析、与标准块比较
/// 都用这个形态：标准块自身以条目起头、以换行结尾。
fn block_body(text: &str) -> Option<&str> {
    let (begin, end) = block_range(text)?;
    let body = &text[begin + BEGIN.len()..end - END.len()];
    Some(body.strip_prefix("\r\n").or_else(|| body.strip_prefix('\n')).unwrap_or(body))
}

/// 带托管标记的块属于哪种模式。插件页的开关只改 `disabled`，不影响判断。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ManagedKind {
    /// 官方 Cua Driver 提供方（历史写法）。
    Driver,
    /// 含 `helperPath:`，或含官方 Windows 后端条目本身（rc.2 接管后的块没有 `helperPath`）。
    Helper,
    /// 两者都没有（被手改过）：拿不准，自动场合不动它。
    Other,
}

fn managed_kind(body: &str) -> ManagedKind {
    if body.contains(NATIVE_PLUGIN) {
        ManagedKind::Driver
    } else if body.contains("helperPath:") || body.contains(&format!("'{WINDOWS_PLUGIN}'")) {
        ManagedKind::Helper
    } else {
        ManagedKind::Other
    }
}

/// 文件里是否已经引用了官方 Cua Driver 插件——不论是不是壳写入的。
/// 防重复追加：别的工具改写覆盖层时可能抹掉注释标记，或用户自己手加过条目；
/// 此时再插入一份同 id 条目会让 dsh 加载器因 id 冲突拒绝整层覆盖。
fn references_native_plugin(text: &str) -> bool {
    text.contains(NATIVE_PLUGIN)
}

fn overlay_mode(text: &str) -> OverlayMode {
    match block_body(text).map(managed_kind) {
        Some(ManagedKind::Driver) => OverlayMode::Driver,
        Some(ManagedKind::Helper) => OverlayMode::Helper,
        Some(ManagedKind::Other) | None if references_native_plugin(text) => OverlayMode::Unmanaged,
        Some(ManagedKind::Other) | None => OverlayMode::Default,
    }
}

fn unquote(s: &str) -> &str {
    s.trim().trim_matches(|c| c == '\'' || c == '"')
}

/// 运行时是否已处于「组合包被上游移除」的世界（dsh 0.3.0-rc.2 起）：组合包 patch 不在位、
/// 而新的注册器包在位。两个证据都要——单测的隔离运行时通常两个都没有，不能算「已移除」；
/// 运行时未就绪（读不到 dsh 包目录）也不算。
fn bundle_retired() -> bool {
    let Some(dir) = runtime::dsh_package_dir() else {
        return false;
    };
    // CUA_BUNDLE / COMPUTER_USE_PLUGIN 自带 `@deepseek-ai/` 前缀，直接拼在包的 node_modules 下
    let modules = dir.join("node_modules");
    !modules.join(CUA_BUNDLE).is_dir() && modules.join(COMPUTER_USE_PLUGIN).is_dir()
}

/// 在 patch 文本里按包名找一个条目，返回**整条目的文本**（含 `- id:` 行与全部子键），
/// 缩进归一成托管块顶层条目的写法（首行 `- `，子键 2 格）。扫描规则与「每个 `- ` 行都当
/// 候选条目」一致，命名判定只看条目的**直接键**——外层 `- insert:` 行的深层子行里可能有
/// name 相符的条目，整段拿来归一会把嵌套原样搬进块。找不到是 None。
fn entry_text(text: &str, plugin: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let mut found: Option<(usize, Vec<String>)> = None;
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_start();
        if !(t == "-" || t.starts_with("- ")) {
            i += 1;
            continue;
        }
        let depth = indent_of(lines[i]);
        let mut end = i + 1;
        while end < lines.len() && (lines[end].trim().is_empty() || indent_of(lines[end]) > depth) {
            end += 1;
        }
        let mut keys: Vec<&str> = Vec::new();
        let first = t.strip_prefix("- ").unwrap_or(t).trim_start();
        if !first.is_empty() {
            keys.push(first);
        }
        for l in lines[i + 1..end].iter() {
            if !l.trim().is_empty() && indent_of(l) == depth + 2 {
                keys.push(l.trim_start());
            }
        }
        let named = keys
            .iter()
            .any(|c| c.split_once(':').is_some_and(|(k, v)| k.trim() == "name" && unquote(v.trim()) == plugin));
        if named && found.as_ref().is_none_or(|(d, _)| depth < *d) {
            let rows: Vec<String> = lines[i..end]
                .iter()
                .enumerate()
                .map(|(n, l)| {
                    if n == 0 {
                        l.trim_start().to_string()
                    } else if l.trim().is_empty() {
                        String::new()
                    } else {
                        format!("{}{}", " ".repeat(indent_of(l).saturating_sub(depth)), l.trim_start())
                    }
                })
                .collect();
            found = Some((depth, rows));
        }
        i += 1;
    }
    let (_, rows) = found?;
    Some(rows.join("\n"))
}

/// 组合包被移除后（dsh 0.3.0-rc.2 起）托管块的正文：组合包在 rc.1 及更早经 bundle patch
/// 往 profile 插入的条目改由托管块直接携带——rc.2 的 cua-windows 插件 inject
/// `computerUse`，注册器不在组合里它就加载不起来。
/// `cua-windows` 条目从现有块原样搬（id / inject / 用户改过的 disabled / config 全保留），
/// 没有现有块时按组合包当年的写法兜底；其余条目按组合包 rc.1 的 patch 原样（win32 适用集）。
fn standalone_helper_rows(existing: Option<&str>, nl: &str) -> String {
    let mut cua_windows = existing
        .and_then(|body| entry_text(body, WINDOWS_PLUGIN))
        .unwrap_or_else(|| {
            format!(
                "- id: cua-windows{nl}  name: '{WINDOWS_PLUGIN}'{nl}  inject: [cuaInputPreference]{nl}  config:{nl}    agentPreset: ptc{nl}"
            )
        });
    // bundle 在时 cua-windows 的 `inject` 由组合包那条提供；接管后块就是唯一来源，没有就补上
    // （cuaInputPreference 由 ui-cua 提供，下面一并携带）。
    if !cua_windows.lines().any(|l| l.trim_start().starts_with("inject:")) {
        let mut lines: Vec<String> = cua_windows.split(nl).map(String::from).collect();
        let at = lines
            .iter()
            .position(|l| l.trim_start().starts_with("name:"))
            .map(|i| i + 1)
            .unwrap_or(lines.len());
        lines.insert(at.min(lines.len()), "  inject: [cuaInputPreference]".to_string());
        cua_windows = lines.join(nl);
    }
    if !cua_windows.ends_with(nl) {
        cua_windows.push_str(nl);
    }
    format!(
        "- id: cua-provider-registry{nl}  name: '{COMPUTER_USE_PLUGIN}'{nl}\
         {cua_windows}\
         - id: ui-cua{nl}  name: '{SHARED_UI_PLUGIN}'{nl}\
         - id: frame-forwarding{nl}  name: '@deepseek-ai/dsh-frame-forwarding'{nl}\
         - id: app-cast{nl}  name: '@deepseek-ai/dsh-app-cast'{nl}  inject: [cuaPreviewPreference]{nl}\
         - id: cua-animations{nl}  name: '@deepseek-ai/dsh-cua-animations'{nl}  inject: [cuaAnimationPreference]{nl}"
    )
}

/// 块里顶层覆盖条目（行首 `- id: x`）的 `disabled:` 字面值。嵌套条目（`- insert:` 下的）
/// 不算：插件页的开关只改顶层条目。
fn top_level_disabled(block: &str) -> Vec<(String, Option<bool>)> {
    let mut rows: Vec<(String, Option<bool>)> = Vec::new();
    let mut current = None;
    for line in block.lines() {
        if let Some(id) = line.strip_prefix("- id:") {
            rows.push((unquote(id).to_string(), None));
            current = Some(rows.len() - 1);
        } else if line.starts_with("- ") {
            current = None;
        } else if let (Some(i), Some(v)) = (current, line.trim_start().strip_prefix("disabled:")) {
            match v.trim() {
                "true" => rows[i].1 = Some(true),
                "false" => rows[i].1 = Some(false),
                _ => {}
            }
        }
    }
    rows
}

/// 把用户在插件页改过的开关（顶层条目的 `disabled:` 字面值）带进新块，其余以新块为准。
/// 启动自检若直接按标准块覆盖，等于不声不响地撤销用户的手动操作（2026-12-02 用户手动
/// 打开两个条目后即如此）。只带 `disabled`：条目 id、包名、insert 都以新块为准——
/// 那些是结构，改错了组合就加载不起来；`disabled` 是用户的取舍，后果由告知承担。
/// 新块里没有 `disabled` 行的条目而用户设过，就在条目末尾补一行。
fn carry_user_toggles(existing: &str, canonical: &str) -> String {
    /// 顶层条目结束：它没有 `disabled` 行而用户设过，就补一行。
    fn close_row(out: &mut Vec<String>, user: &[(String, Option<bool>)], id: Option<&str>, emitted: bool) {
        if emitted {
            return;
        }
        if let Some(id) = id {
            if let Some((_, Some(flag))) = user.iter().find(|(u, _)| u == id) {
                out.push(format!("  disabled: {flag}"));
            }
        }
    }
    let user = top_level_disabled(existing);
    let nl = newline_of(canonical);
    let mut lines: Vec<&str> = canonical.split(nl).collect();
    let trailing_newline = lines.last().is_some_and(|l| l.is_empty());
    if trailing_newline {
        lines.pop();
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 1);
    let mut current: Option<String> = None;
    let mut emitted = false;
    for line in lines {
        if let Some(id) = line.strip_prefix("- id:") {
            close_row(&mut out, &user, current.as_deref(), emitted);
            current = Some(unquote(id).to_string());
            emitted = false;
            out.push(line.to_string());
        } else if line.starts_with("- ") {
            close_row(&mut out, &user, current.as_deref(), emitted);
            current = None;
            emitted = false;
            out.push(line.to_string());
        } else {
            let mut replaced = line.to_string();
            if let Some(id) = current.as_deref() {
                if let Some(rest) = line.trim_start().strip_prefix("disabled:") {
                    let literal = rest.trim();
                    if literal == "true" || literal == "false" {
                        emitted = true;
                        if let Some((_, Some(flag))) = user.iter().find(|(u, _)| u == id) {
                            let indent = &line[..line.len() - line.trim_start().len()];
                            replaced = format!("{indent}disabled: {flag}");
                        }
                    }
                }
            }
            out.push(replaced);
        }
    }
    close_row(&mut out, &user, current.as_deref(), emitted);
    if trailing_newline {
        out.push(String::new());
    }
    out.join(nl)
}

/// 追加 / 原位替换托管块，正文由调用方给；文件其余内容逐字节不动。
/// 文件没有托管标记、却已引用官方 Cua Driver 插件（非壳写入）时原样返回——
/// 再追加一份同 id 的 insert 条目会让 dsh 加载器拒绝整层覆盖。
fn upsert_with(text: &str, body: &str) -> String {
    if block_range(text).is_none() && references_native_plugin(text) {
        return text.to_string();
    }
    let nl = newline_of(text);
    match block_range(text) {
        Some((begin, end)) => {
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..begin]);
            out.push_str(BEGIN);
            out.push_str(nl);
            out.push_str(body);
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
            out.push_str(body);
            out.push_str(END);
            out.push_str(nl);
            out
        }
    }
}

/* ── profile 选择与清单摘除 ── */

fn profiles_root() -> std::path::PathBuf {
    crate::install::dsh_home().join("profiles")
}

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
fn target_profiles_under(profiles_root: &Path) -> Vec<String> {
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

fn target_profiles() -> Vec<String> {
    target_profiles_under(&profiles_root())
}

/// 从 profile 清单的 `dsh.profile.bundles` 里摘除指定的组合包引用（rc.2 起上游不再携带
/// cua 组合包；引用留着的话，每次启动都报 `skipping profile bundle`）。其余字段与排版
/// 无关的键原样保留（JSON 重排无注释可丢）。返回是否写盘。
fn prune_profile_bundle(name: &str, bundle: &str) -> Result<bool, String> {
    let path = profiles_root().join(name).join("package.json");
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("读取失败（{}）：{e}", path.display()))?;
    let mut manifest: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析失败（{}）：{e}", path.display()))?;
    let Some(bundles) = manifest
        .get_mut("dsh")
        .and_then(|d| d.get_mut("profile"))
        .and_then(|p| p.get_mut("bundles"))
        .and_then(|b| b.as_array_mut())
    else {
        return Ok(false);
    };
    let before = bundles.len();
    bundles.retain(|b| b.as_str() != Some(bundle));
    if bundles.len() == before {
        return Ok(false);
    }
    let mut next = serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化失败：{e}"))?;
    next.push('\n');
    runtime::write_atomic(&path, next.as_bytes())
        .map(|_| true)
        .map_err(|e| format!("写入失败（{}）：{e}", path.display()))
}

pub(crate) fn log(msg: &str) {
    if let Some(mut f) = runtime::open_log_append() {
        let _ = writeln!(f, "[cua-provider] {msg}");
    }
}

/* ── 启动自检 ── */

/// 每轮启动服务前把选过电脑操作组合包的 profile 迁移到 rc.2 写法：
///  - helper 模式的托管块改写为「全条目」形态（standalone_helper_rows：注册器 +
///    cua-windows + ui-cua 等，用户开关与条目配置保留）；
///  - profile 清单 `dsh.profile.bundles` 里失效的组合包引用统一摘除（托管与否都摘）。
/// 摘除后该 profile 退出 target_profiles()——托管块自足，此后不再需要壳对齐。
/// 返回要告知用户的事项（日志由各处自己留）。
pub fn refresh_managed_blocks() -> Vec<String> {
    if !cfg!(windows) || !bundle_retired() {
        return Vec::new();
    }
    let mut notes = Vec::new();
    for name in target_profiles() {
        let patch = profiles_root().join(&name).join("cordis.patch.yml");
        let Ok(text) = std::fs::read_to_string(&patch) else {
            continue;
        };
        // 只动壳托管的 helper 块；Default（无条目）、Driver（历史遗留）、Unmanaged（用户
        // 自己管）都不插手。清单摘除在下面统一做，不受模式限制。
        if overlay_mode(&text) != OverlayMode::Helper {
            continue;
        }
        let Some(body) = block_body(&text) else { continue };
        let canonical = standalone_helper_rows(Some(body), newline_of(&text));
        let merged = carry_user_toggles(body, &canonical);
        if merged == body {
            continue;
        }
        match runtime::write_atomic(&patch, upsert_with(&text, &merged).as_bytes()) {
            Ok(()) => {
                log(&format!("{name}：启动自检，托管块已按 rc.2 起的组合包移除写法接管原组合包条目"));
                notes.push(format!(
                    "{name}：电脑操作组合包已被上游移除（rc.2 起不再随运行时携带）：原组合包的条目已改由托管块携带\
                     （注册器、ui-cua 等一并带上，你改过的开关保留）"
                ));
            }
            Err(e) => {
                log(&format!(
                    "{name}：[warn] 启动自检：接管组合包条目未完成（{}）：{e}",
                    patch.display()
                ));
                notes.push(format!("{name}：电脑操作组合包的条目接管未完成：{e}"));
            }
        }
    }
    // 失效引用统一摘除（托管与否都摘）——上游的 RETIRED_BUNDLES 不含这个包，不摘的话
    // 每次启动都报 `skipping profile bundle`。
    for name in target_profiles() {
        if !profile_has_cua_bundle(&profiles_root().join(&name)) {
            continue;
        }
        match prune_profile_bundle(&name, CUA_BUNDLE) {
            Ok(true) => {
                log(&format!(
                    "{name}：上游已移除电脑操作组合包，失效的 bundle 引用已从 profile 清单摘除"
                ));
                notes.push(format!(
                    "{name}：电脑操作组合包已被上游移除（rc.2 起不再随运行时携带），profile 清单里失效的 \
                     bundle 引用已摘除"
                ));
            }
            Ok(false) => {}
            Err(e) => {
                log(&format!("{name}：[warn] 摘除失效的电脑操作组合包引用未完成：{e}"));
                notes.push(format!("{name}：电脑操作组合包的失效引用未摘除（不影响其余功能）：{e}"));
            }
        }
    }
    notes
}

/// 自检并把结果告诉用户。每个进程只通知一次：同一轮运行里服务会多次重启，同一条提示
/// 不必反复弹（日志每次都留）。
pub fn refresh_and_notify(app: &tauri::AppHandle) {
    let notes = refresh_managed_blocks();
    if notes.is_empty() || NOTIFIED.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::notifications::present(app, "电脑操作", &notes.join("\n"));
}

static NOTIFIED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 仿真实 cordis.patch.yml 的形态：文件头注释 + 按 id 覆盖 + insert 列表 + 尾部条目。
    const USER_PATCH: &str = "# Your patch layer for this dsh profile, applied after every bundle layer:\n\
                              # a top-level YAML array of loader patch entries.\n\
                              - id: ui-theme\n  name: \"@deepseek-ai/dsh-client-ui-theme\"\n  config:\n    preference: system\n\
                              - insert:\n    - id: preset-architect\n      name: '@deepseek-ai/dsh-agent-preset'\n      config:\n        id: architect\n\
                              - id: session-log-deepseek\n  name: \"@deepseek-ai/dsh-session-log-deepseek\"\n  config:\n    enabled: false\n";

    /// 已安装组合包的 patch（隔离用例里落盘的假件），与 0.3.0-rc.1 真实的
    /// `dsh-cua-bundle/cordis.patch.yml` 同形：条目嵌在 `- insert:` 下，cua-windows 条目带
    /// `disabled: !!js …`、`inject` 与 `config.agentPreset: ptc`，共享权限界面条目 id 为
    /// `ui-cua`。
    const BUNDLE_PATCH: &str = "- insert:\n    - id: cua-provider-registry\n      name: '@deepseek-ai/dsh-computer-use'\n    \
                                - id: cua-macos\n      name: '@deepseek-ai/dsh-cua-macos'\n      inject: [cuaInputPreference]\n      disabled: !!js process.platform !== 'darwin'\n    \
                                - id: cua-windows\n      name: '@deepseek-ai/dsh-cua-windows'\n      inject: [cuaInputPreference]\n      disabled: !!js process.platform !== 'win32'\n      config:\n        agentPreset: ptc\n    \
                                - id: ui-cua\n      name: '@deepseek-ai/dsh-cua'\n";

    /// 自带运行时「在场」的最小假件（ready_root 只看三个文件）、已安装 dsh 的版本、组合包 patch；
    /// profile `web`（被测）、`fresh`（同样选了组合包、未托管）、`plain`（没选组合包）。
    #[cfg(windows)]
    fn isolated_cua_setup(name: &str) -> Option<PathBuf> {
        runtime::tests::isolated_case(name, |dir| {
            let mk = |p: &Path, text: &str| {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            };
            let data = runtime::tests::data_base(dir).join("dsh-desktop-app-data");
            mk(&data.join("node/node.exe"), "");
            mk(&data.join("node/node_modules/npm/bin/npm-cli.js"), "");
            mk(&data.join("node/node_modules/@deepseek-ai/dsh/lib/bin.js"), "");
            mk(
                &data.join("node/node_modules/@deepseek-ai/dsh/package.json"),
                r#"{"name":"@deepseek-ai/dsh","version":"0.3.0-rc.1"}"#,
            );
            mk(
                &data.join("node/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai/dsh-cua-bundle/cordis.patch.yml"),
                BUNDLE_PATCH,
            );
            let profiles = data.join("home/profiles");
            let with_cua = r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-cua-bundle"]}}}"#;
            mk(&profiles.join("web/package.json"), with_cua);
            mk(&profiles.join("web/cordis.patch.yml"), USER_PATCH);
            mk(&profiles.join("fresh/package.json"), with_cua);
            mk(&profiles.join("fresh/cordis.patch.yml"), USER_PATCH);
            mk(&profiles.join("plain/package.json"), r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base"]}}}"#);
            mk(&profiles.join("plain/cordis.patch.yml"), USER_PATCH);
        })
    }

    #[cfg(windows)]
    fn profile_patch(name: &str) -> String {
        std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml")).unwrap()
    }

    #[cfg(windows)]
    fn write_profile(name: &str, text: &str) {
        std::fs::write(profiles_root().join(name).join("cordis.patch.yml"), text).unwrap();
    }

    #[cfg(windows)]
    fn make_helper(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "fake").unwrap();
    }

    #[cfg(windows)]
    fn make_bundled_helper() -> PathBuf {
        let exe = runtime::dsh_package_dir()
            .unwrap()
            .join("node_modules")
            .join(WINDOWS_PLUGIN)
            .join("native/bin/win-x64")
            .join("dsh-cua-windows.exe");
        make_helper(&exe);
        exe
    }

    /// 追加 / 原位替换 / 移除的往返：用户内容逐字节不动；重复执行不得产生第二个块；
    /// 空文件与未收尾的文件都能处理；CRLF 跟随原有换行风格。
    #[test]
    fn upsert_remove_and_idempotence() {
        let body = standalone_helper_rows(None, "\n");
        let with_block = upsert_with(USER_PATCH, &body);
        assert!(block_range(&with_block).is_some());
        assert!(with_block.starts_with(USER_PATCH.trim_end_matches('\n')), "用户内容必须原样保留在块之前");
        assert_eq!(with_block.matches(BEGIN).count(), 1);
        assert_eq!(with_block.matches(END).count(), 1);
        // 旧块被改动过也原位替换，不留残片
        let stale = with_block.replace("agentPreset: ptc", "agentPreset: other");
        assert_eq!(upsert_with(&stale, &body), with_block);
        // 空文件与未收尾的文件
        let empty = upsert_with("", &body);
        assert!(block_range(&empty).is_some());
        let unterminated = " - id: ui-theme\n   name: \"x\"";
        let with_block = upsert_with(unterminated, &body);
        assert!(with_block.starts_with(" - id: ui-theme\n   name: \"x\"\n\n"), "先补齐行尾再空行隔开");
        // CRLF 文件同样处理，且块跟随原有换行风格
        let crlf = USER_PATCH.replace('\n', "\r\n");
        let with_block = upsert_with(&crlf, &standalone_helper_rows(None, "\r\n"));
        assert!(block_range(&with_block).is_some());
        assert!(!with_block.replace("\r\n", "").contains('\n'), "CRLF 文件不得混入裸 LF");
    }

    #[test]
    fn block_is_a_trailing_yaml_comment_delimited_array_continuation() {
        let body = standalone_helper_rows(None, "\n");
        let with_block = upsert_with(USER_PATCH, &body);
        let block = &with_block[USER_PATCH.len()..];
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], BEGIN);
        assert_eq!(lines.last().copied(), Some(END));
        assert!(block.ends_with('\n'));
        assert!(lines[2..lines.len() - 1].join("\n").contains(WINDOWS_PLUGIN));
    }

    /// 四种模式分得清；插件页的开关（只改 `disabled`）不影响判断；历史 Driver 块按
    /// NATIVE_PLUGIN 识别（refresh 对它不插手）。
    #[test]
    fn overlay_modes_are_told_apart_and_toggles_do_not_change_them() {
        assert_eq!(overlay_mode(USER_PATCH), OverlayMode::Default);
        assert_eq!(overlay_mode(""), OverlayMode::Default);
        let body = standalone_helper_rows(None, "\n");
        let helper = upsert_with(USER_PATCH, &body);
        assert_eq!(overlay_mode(&helper), OverlayMode::Helper);
        // 插件页开关加在 helper 块的 cua-windows 条目上（setIn 只动 disabled，config 保留）
        let helper_toggled = helper.replace("  config:\n    agentPreset:", "  disabled: false\n  config:\n    agentPreset:");
        assert_eq!(overlay_mode(&helper_toggled), OverlayMode::Helper);
        // 历史 Driver 块（手造，带托管标记）：按 NATIVE_PLUGIN 识别
        let driver = format!(
            "{USER_PATCH}\n{BEGIN}\n- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n\
             - id: ui-cua\n  name: '{SHARED_UI_PLUGIN}'\n  disabled: true\n\
             - insert:\n    - id: cua-driver-native\n      name: '{NATIVE_PLUGIN}'\n{END}\n"
        );
        assert_eq!(overlay_mode(&driver), OverlayMode::Driver);
        assert_eq!(overlay_mode(&driver.replace("disabled: true", "disabled: false")), OverlayMode::Driver);
        let hand_written = format!("{USER_PATCH}- insert:\n    - id: mine\n      name: '{NATIVE_PLUGIN}'\n");
        assert_eq!(overlay_mode(&hand_written), OverlayMode::Unmanaged);
        // 带标记但内容两样都不是（被手改过）：拿不准，当作组合包默认
        assert_eq!(overlay_mode(&format!("{USER_PATCH}\n{BEGIN}\n- id: whatever\n{END}\n")), OverlayMode::Default);
        assert_eq!(overlay_mode(&format!("{hand_written}\n{BEGIN}\n- id: whatever\n{END}\n")), OverlayMode::Unmanaged);
    }

    /// 启动自检不得撤销用户在插件页改过的开关（2026-12-02：用户手动打开后被悄悄关回）。
    /// 只带 `disabled`；条目 id、包名、insert 都以新块为准。块已是标准写法时结果逐字节不变。
    #[test]
    fn carry_user_toggles_keeps_manual_switches_and_fixes_structure() {
        let canonical = standalone_helper_rows(None, "
");
        assert_eq!(carry_user_toggles(&canonical, &canonical), canonical);
        // 用户关掉了 cua-windows（开关插在条目中段）：值带过去，位置归新块结构（条目末尾补一行）
        let user = canonical.replace("  inject: [cuaInputPreference]", "  disabled: true
  inject: [cuaInputPreference]");
        let merged = carry_user_toggles(&user, &canonical);
        let expected = canonical.replace("    agentPreset: ptc
", "    agentPreset: ptc
  disabled: true
");
        assert_eq!(merged, expected, "开关值保留，位置归新块结构");
        assert_eq!(carry_user_toggles(&merged, &canonical), merged, "幂等");
        // 排版差异不属于「开关」，以新块为准
        let messy = user.replace("- id: cua-windows", "
- id: cua-windows");
        assert_eq!(carry_user_toggles(&messy, &canonical), merged, "排版归新块，开关归用户");
        // 嵌套条目（insert 下）的 disabled 不属于顶层开关，不带
        let nested = format!("{USER_PATCH}- insert:
    - id: mine
      name: 'other'
      disabled: true
");
        assert_eq!(carry_user_toggles(&nested, &canonical), canonical, "insert 下的 disabled 不是顶层开关");
        // CRLF：换行风格不变；三个条目都带上了用户设过的开关
        let crlf_canonical = standalone_helper_rows(None, "
");
        let crlf_user = crlf_canonical.replace("  inject:", "  disabled: true
  inject:");
        let crlf_expected = crlf_canonical
            .replace("    agentPreset: ptc
", "    agentPreset: ptc
  disabled: true
")
            .replace("  inject: [cuaPreviewPreference]
", "  inject: [cuaPreviewPreference]
  disabled: true
")
            .replace("  inject: [cuaAnimationPreference]
", "  inject: [cuaAnimationPreference]
  disabled: true
");
        assert_eq!(carry_user_toggles(&crlf_user, &crlf_canonical), crlf_expected);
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

    /// 覆盖层已引用官方插件但没有托管标记（别的工具抹掉了注释，或用户手加的条目）：
    /// 不得再追加一份——重复的同 id 条目会让 dsh 加载器拒绝整层覆盖。
    #[test]
    fn never_duplicates_an_unmanaged_reference() {
        let hand_written = format!(
            "{USER_PATCH}- insert:\n    - id: mine\n      name: '{NATIVE_PLUGIN}'\n"
        );
        assert_eq!(overlay_mode(&hand_written), OverlayMode::Unmanaged);
        let body = standalone_helper_rows(None, "\n");
        assert_eq!(upsert_with(&hand_written, &body), hand_written, "不得改动非壳写入的条目");
        assert!(block_range(&hand_written).is_none());
    }

    /// `standalone_helper_rows` 的形状：注册器排最前（rc.2 的 cua-windows inject
    /// `computerUse`，没有它加载不起来）；cua-windows 条目原样搬（inject、用户开关、config），
    /// 没有时补 inject；ui-cua（提供三个 preference 服务）与 app-cast / cua-animations 一并
    /// 携带；`dsh-cua-macos` 是 darwin 门控且 rc.2 树已不带，不接管。
    #[test]
    fn standalone_rows_carry_the_retired_bundle_entries() {
        let existing = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n  config:\n    agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(existing), "\n");
        assert!(
            rows.starts_with("- id: cua-provider-registry\n  name: '@deepseek-ai/dsh-computer-use'\n"),
            "注册器排最前：{rows}"
        );
        assert!(
            rows.contains(existing),
            "cua-windows 条目原样搬（inject、用户开关、config）：{rows}"
        );
        for (id, name) in [
            ("ui-cua", "@deepseek-ai/dsh-cua"),
            ("frame-forwarding", "@deepseek-ai/dsh-frame-forwarding"),
            ("app-cast", "@deepseek-ai/dsh-app-cast"),
            ("cua-animations", "@deepseek-ai/dsh-cua-animations"),
        ] {
            assert!(rows.contains(&format!("- id: {id}\n  name: '{name}'")), "{id}: {rows}");
        }
        assert!(rows.contains("inject: [cuaPreviewPreference]"), "{rows}");
        assert!(rows.contains("inject: [cuaAnimationPreference]"), "{rows}");
        assert!(!rows.contains("cua-macos"), "darwin 门控且树里已不带：{rows}");

        // 旧写法的块（无 inject——bundle 在时它由组合包提供）：接管时补上
        let legacy = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  disabled: true\n  config:\n    agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(legacy), "\n");
        assert!(
            rows.contains(
                "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n"
            ),
            "缺 inject 时补在 name 之后：{rows}"
        );

        // 没有现有块：按组合包当年的写法兜底（inject 必须自带）
        let fallback = standalone_helper_rows(None, "\n");
        assert!(
            fallback.contains("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n"),
            "{fallback}"
        );

        // 嵌套条目（组合包 patch 的 `- insert:` 形态）也能归一提取
        let nested = "- insert:\n    - id: cua-windows\n      name: '@deepseek-ai/dsh-cua-windows'\n      inject: [cuaInputPreference]\n      config:\n        agentPreset: ptc\n";
        let rows = standalone_helper_rows(Some(nested), "\n");
        assert!(
            rows.contains("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  config:\n    agentPreset: ptc\n"),
            "嵌套归一成顶层写法：{rows}"
        );
    }

    /// 组合包被上游移除（dsh 0.3.0-rc.2 起）后的启动自检：托管块按新写法接管原组合包条目
    /// （注册器最要紧——rc.2 的 cua-windows inject `computerUse`，没有它加载不起来；inject、
    /// 用户开关与条目配置保留），选过组合包的 profile（托管与否）清单里的失效引用统一摘除；
    /// 幂等；没选组合包的 profile 不动。
    #[cfg(windows)]
    #[test]
    fn migrate_bundle() {
        const NAME: &str = "cua_provider::tests::migrate_bundle";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        // rc.2 世界：组合包不在位、注册器包在位；包自带的 helper 照旧在位
        let modules = runtime::dsh_package_dir().unwrap().join("node_modules");
        let bundle_dir = modules.join(CUA_BUNDLE).canonicalize().unwrap();
        std::fs::remove_dir_all(&bundle_dir).unwrap();
        std::fs::create_dir_all(modules.join(COMPUTER_USE_PLUGIN)).unwrap();
        make_bundled_helper();
        assert!(bundle_retired(), "前提：判定为组合包已移除");
        // 用户的托管块：v0.1.99 时代的写法（cua-windows 无 inject——bundle 在时它由组合包提供），
        // 用户在插件页把 cua-windows 关掉了
        let old_body = format!(
            "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n  config:\n    agentPreset: ptc\n"
        );
        write_profile("web", &upsert_with(USER_PATCH, &old_body));
        assert_eq!(overlay_mode(&profile_patch("web")), OverlayMode::Helper);

        let notes = refresh_managed_blocks();
        let text = profile_patch("web");
        let body = block_body(&text).unwrap();
        assert!(
            body.starts_with("- id: cua-provider-registry\n  name: '@deepseek-ai/dsh-computer-use'\n"),
            "注册器排最前（cua-windows inject `computerUse`）：{body}"
        );
        assert!(
            body.contains(
                "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  disabled: true\n  config:\n    agentPreset: ptc\n"
            ),
            "cua-windows 原样接管且补上 inject（bundle 不在了没人提供），用户开关与配置保留：{body}"
        );
        assert!(body.contains("- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'"), "ui-cua 一并携带（三个 preference 服务由它提供）：{body}");
        assert!(body.contains("- id: frame-forwarding"), "{body}");
        assert!(body.contains("- id: app-cast"), "{body}");
        assert!(body.contains("- id: cua-animations"), "{body}");
        assert_eq!(overlay_mode(&text), OverlayMode::Helper);
        assert!(text.starts_with(USER_PATCH), "用户内容逐字节不动");
        // 选过组合包的 profile（托管与否）清单里的失效引用都摘了
        for name in ["web", "fresh"] {
            let manifest = std::fs::read_to_string(profiles_root().join(name).join("package.json")).unwrap();
            assert!(!manifest.contains("dsh-cua-bundle"), "{name}: {manifest}");
        }
        assert!(notes.iter().any(|n| n.contains("组合包已被上游移除")), "{notes:?}");
        // 摘除后 web 退出 target_profiles()（块已自足，不需要壳再对齐）；再跑一轮无提示
        assert!(refresh_managed_blocks().is_empty(), "已迁移：不再有提示");
        assert_eq!(profile_patch("web"), text, "已迁移：不写盘");
        // 没选组合包的 profile 不动
        assert_eq!(profile_patch("plain"), USER_PATCH);
    }
}
