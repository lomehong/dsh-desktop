//! Windows 电脑操作：启动自检把旧托管块精简为用户自己的设置（v0.1.103，2026-12-16）。
//!
//! 历史（完整脉络见记忆与 git）：
//!  - v0.1.94（2026-12-01）：cua 组合包启用的 `cua-windows` 需要 `dsh-cua-windows.exe`，上游
//!    从未发布过它——壳提供 `--cua-provider` 与托盘切换：① 官方源码在本机构建 helper 经
//!    `helperPath` 接入；② 换 Cua Driver 提供方。本模块当年有整套切换/构建/托管机器。
//!  - v0.1.95（12-06）：0.2.3-alpha.4 起 npm 包自带官方 helper——不构建、不写 `helperPath`、
//!    不托管共享服务（alpha.3 的提权托管见 cua_shared_service.rs）。
//!  - v0.1.101（12-15）：0.3.0-rc.2 起上游不再发布 `dsh-cua-bundle`（npm 上最后一个版本是
//!    0.3.0-rc.1）。
//!    当时判断「上游把 profile 丢下了」，启动自检把托管块改写成六个顶层条目的「接管」形态。
//!  - v0.1.103（12-16，适配 rc.3 时更正）：上面那个判断是错的。rc.1 起 Web 组合自带
//!    `@deepseek-ai/dsh-web-app/cua.patch.yml`（上游升级指南 `cua-bundle-retired` /
//!    `cua-default-enabled`）：ui-cua 与 `cua-runtime` 分组（注册器 / cua-windows / 投屏 / 动画）
//!    由上游插入，rc.2 起 `ui-cua.enabled` 默认开启。include 的非 insert 补丁条目只能在已挂载
//!    的树里按 id 找到目标后**就地整键覆盖**，找不到就跳过——壳写进块的条目从来不是「接管
//!    插入」而是覆盖，其中抄自 rc.1 组合包的 `inject: [cua…Preference]` 盖掉了上游的
//!    `inject: [cuaEnabled]`：那是 `cua-runtime` 分组在用户关掉「自动电脑操作」时卸载这些行的
//!    依据（用官方 include 插件对真实组合实证过）。
//!
//! 现在本模块做两件事（都只在「组合包已移除」的运行时上，启动服务前跑一次）：
//!  1. 把电脑操作的托管块**精简为只留用户自己的设置**（ui-cua 的 config、各条目的 disabled、
//!     与上游不同的提供方 config），条目的门控交还上游；
//!  2. 把 profile 清单里失效的组合包引用摘除。
//! 此后电脑操作的组合完全归上游：`cua-windows` 包由运行时树携带（dsh-cua-mcp 依赖它），版本
//! 随运行时走。切换/构建/托管机器已删除（v0.1.102），官方流程不需要壳参与。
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

/// 组合包：`dsh.profile.bundles` 里引用它的 profile 需要摘除失效引用。
const CUA_BUNDLE: &str = "@deepseek-ai/dsh-cua-bundle";
/// Windows 后端提供方（上游条目 id `cua-windows`，挂在 `cua-runtime` 分组下）。
const WINDOWS_PLUGIN: &str = "@deepseek-ai/dsh-cua-windows";
/// 它在上游组合里的条目 id——提供方 config 只对这一个条目做「与上游相同则不留」的判定。
const WINDOWS_ENTRY_ID: &str = "cua-windows";
/// 电脑操作提供方注册器（上游条目 id `cua-provider-registry`）：它与组合包 patch 的有无
/// 一起用来判定运行时已进入「组合包被移除」的世界。
const COMPUTER_USE_PLUGIN: &str = "@deepseek-ai/dsh-computer-use";
/// 官方 Cua Driver 提供方（历史提供方）：`managed_kind` 与防重复追加的判定仍按它识别
/// 遗留的 Driver 块（refresh 对这种块不插手）。
const NATIVE_PLUGIN: &str = "@deepseek-ai/dsh-experimental-computer-use-cua-driver-native";
/// 上游 Web 组合曾经自带的提供方配置：`cua.patch.yml` 里 `cua-windows` 条目的 `config.agentPreset: ptc`
/// （0.3.0-rc.1 起在位，**0.4.1 起上游去掉了**——原生提供方不再给每个 Agent 注册电脑操作工具，改由
/// 预设加载 `@deepseek-ai/dsh-tool-cua`）。壳历年的托管块把它原样抄了一遍；精简旧块时与它相同的
/// 提供方 config 不留——那是壳当年抄进去的副本，不是用户的设置。
/// 这条规则只作用于待精简的旧 helper 块；0.4.1 起用户若在 overlay 里给 `cua-windows` 写这个 config，
/// 含义是主动把提供方指到某个预设，那是用户条目、不带托管标记，壳不会碰。
const UPSTREAM_PROVIDER_CONFIG: &str = "agentPreset: ptc";
/// 托管块里壳写过的条目 id（上游 `cua.patch.yml` 里的 id）。不在表里的条目不是壳写的，原样保留。
const SHELL_ENTRY_IDS: [&str; 6] = [
    "cua-provider-registry",
    "cua-windows",
    "ui-cua",
    "frame-forwarding",
    "app-cast",
    "cua-animations",
];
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
    /// 托管块：官方 Windows 后端（含 cua-windows 条目；v0.1.101 起还带其余电脑操作条目）。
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
    /// 含 `helperPath:`，或含官方 Windows 后端条目本身（v0.1.101 之后的块没有 `helperPath`）。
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

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// 行的键名（首个 `:` 之前）。没有键的行（列表项等）返回去掉首尾空白的整行。
fn key_of(line: &str) -> &str {
    line.trim_start().split(':').next().unwrap_or("").trim()
}

/// 托管块的一个条目键（键行 + 更深的子行）按精简规则放进 `kept`：
///  - `inject` 不留——壳写的都是抄自 rc.1 组合包的旧 preference 名，上游条目靠
///    `inject: [cuaEnabled]` 被 `cua-runtime` 分组按需卸载；
///  - `cua-windows` 的 config 去掉 alpha.3 时代的 `helperPath`（本机构建路线已不存在），
///    剩下的恰是上游自带的那份（`agentPreset: ptc`）或什么都不剩时整段不留。
fn keep_segment(segment: &[&str], id: &str, kept: &mut Vec<String>) {
    let Some((head, nested)) = segment.split_first() else {
        return;
    };
    let key = key_of(head);
    if key == "inject" {
        return;
    }
    let mut nested: Vec<&str> = nested.to_vec();
    if id == WINDOWS_ENTRY_ID && key == "config" {
        nested.retain(|l| !(indent_of(l) == 4 && key_of(l) == "helperPath"));
        if nested.is_empty() || (nested.len() == 1 && nested[0].trim() == UPSTREAM_PROVIDER_CONFIG) {
            return;
        }
    }
    kept.push(head.trim_end().to_string());
    kept.extend(nested.iter().map(|l| l.trim_end().to_string()));
}

/// 精简托管块，只留用户自己的设置。返回 `None` 表示块不是壳写过的形态（拿不准，不动它）；
/// 返回空串表示没有任何需要保留的设置（整块可移除）。
///
/// 保留的是用户的东西：`ui-cua` 的 config（开关、系统输入限制等）、各条目的 `disabled`、
/// 与上游不同的提供方 config。只剩 id 与 name 的条目删掉——include 的非 insert 补丁条目
/// 只能就地覆盖已挂载的同 id 条目，这样的条目除了盖掉上游的键之外没有任何作用。
/// 不认识的条目 id 不是壳写的，原样保留（连它的 inject 一起）。
fn trimmed_block(body: &str) -> Option<String> {
    let lines: Vec<&str> = body.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        // 条目首行：行首 `- id: x`；其后以空格起头的行都是它的子行
        let first = lines[i];
        let id = unquote(first.strip_prefix("- id:")?);
        let start = i;
        i += 1;
        while i < lines.len() && lines[i].starts_with(' ') {
            i += 1;
        }
        let entry = &lines[start..i];
        // 子行缩进至少 2：更浅说明是嵌在列表里的条目，不是壳写的顶层形态
        if entry.iter().skip(1).any(|l| indent_of(l) < 2) {
            return None;
        }
        if !SHELL_ENTRY_IDS.contains(&id) {
            out.extend(entry.iter().map(|l| l.trim_end().to_string()));
            continue;
        }
        let mut kept: Vec<String> = Vec::new();
        let mut segment: Vec<&str> = Vec::new();
        for line in entry.iter().skip(1) {
            if indent_of(line) == 2 {
                keep_segment(&segment, id, &mut kept);
                segment.clear();
            }
            segment.push(line);
        }
        keep_segment(&segment, id, &mut kept);
        // 除了 name 什么都不剩：纯覆盖、没有用户设置，删
        if !kept.iter().any(|l| key_of(l) != "name") {
            continue;
        }
        out.push(first.trim_end().to_string());
        out.extend(kept);
    }
    // 与 block_body 的约定一致：非空正文以换行结尾（upsert_with 把正文直接贴在结束标记前）
    let nl = newline_of(body);
    let joined = out.join(nl);
    Some(if joined.is_empty() { joined } else { format!("{joined}{nl}") })
}

/// 追加 / 原位替换 / 移除托管块，正文由调用方给（空正文 = 移除整块）；文件其余内容逐字节不动。
/// 文件没有托管标记、却已引用官方 Cua Driver 插件（非壳写入）时原样返回——
/// 再追加一份同 id 的 insert 条目会让 dsh 加载器拒绝整层覆盖。
fn upsert_with(text: &str, body: &str) -> String {
    if block_range(text).is_none() && references_native_plugin(text) {
        return text.to_string();
    }
    let nl = newline_of(text);
    let Some((begin, end)) = block_range(text) else {
        if body.is_empty() {
            return text.to_string();
        }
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
        return out;
    };
    if body.is_empty() {
        // 移除：连同追加时垫在块前的空行、块后的那个换行一起收走，用户内容回到原样
        let mut head = &text[..begin];
        let mut tail = &text[end..];
        if let Some(rest) = tail.strip_prefix(nl) {
            tail = rest;
        }
        if head.ends_with(&format!("{nl}{nl}")) {
            head = &head[..head.len() - nl.len()];
        } else if head == nl {
            head = "";
        }
        return format!("{head}{tail}");
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..begin]);
    out.push_str(BEGIN);
    out.push_str(nl);
    out.push_str(body);
    out.push_str(END);
    out.push_str(&text[end..]);
    out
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

/// `profiles_root` 下带托管块的 profile 名（按名排序）：只看标记在不在，不看块的内容。
fn managed_block_profiles_under(profiles_root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(profiles_root) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| {
            e.path().is_dir()
                && std::fs::read_to_string(e.path().join("cordis.patch.yml"))
                    .is_ok_and(|t| t.contains(BEGIN))
        })
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    out.sort();
    out
}

/// 组合包被上游移除后（dsh 0.3.0-rc.2 起）每轮启动服务前的自检：
///  1. 电脑操作的托管块精简为只留用户自己的设置（trimmed_block），条目门控交还上游。
///     范围是**所有**带 helper 块的 profile，不看清单里是否还引用组合包——v0.1.101 接管过
///     的 profile 引用早已摘除、不在 target_profiles() 里，而块里还留着旧的 inject 覆盖；
///  2. profile 清单 `dsh.profile.bundles` 里失效的组合包引用摘除（托管与否都摘）。
/// Default（无条目）、Driver（历史遗留）、Unmanaged（用户自己管）的块不碰。
/// 返回要告知用户的事项（日志由各处自己留）。
pub fn refresh_managed_blocks() -> Vec<String> {
    if !cfg!(windows) || !bundle_retired() {
        return Vec::new();
    }
    let mut notes = Vec::new();
    for name in managed_block_profiles_under(&profiles_root()) {
        let patch = profiles_root().join(&name).join("cordis.patch.yml");
        let Ok(text) = std::fs::read_to_string(&patch) else {
            continue;
        };
        if overlay_mode(&text) != OverlayMode::Helper {
            continue;
        }
        let Some(body) = block_body(&text) else { continue };
        let Some(next) = trimmed_block(body) else {
            log(&format!(
                "{name}：[warn] 启动自检：电脑操作托管块不是壳写过的形态，未改动（{}）",
                patch.display()
            ));
            continue;
        };
        if next == body {
            continue;
        }
        let removed = next.is_empty();
        match runtime::write_atomic(&patch, upsert_with(&text, &next).as_bytes()) {
            Ok(()) => {
                log(&format!(
                    "{name}：启动自检，电脑操作托管块已{}（条目由上游 Web 组合自带，门控交还上游）",
                    if removed { "移除" } else { "精简为只留用户设置" }
                ));
                notes.push(format!(
                    "{name}：电脑操作的托管块已{}——这些条目由上游 Web 组合自带，壳此前盖掉了它们的开关门控\
                     （关掉「自动电脑操作」时提供方与投屏不随之卸载），现已交还上游{}",
                    if removed { "移除" } else { "精简" },
                    if removed { "" } else { "；你改过的设置原样保留" }
                ));
            }
            Err(e) => {
                log(&format!(
                    "{name}：[warn] 启动自检：电脑操作托管块精简未完成（{}）：{e}",
                    patch.display()
                ));
                notes.push(format!("{name}：电脑操作托管块的精简未完成（不影响使用）：{e}"));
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

    /// 共享权限界面（上游条目 id `ui-cua`）：用户在「内置插件配置」里改的开关与系统输入限制
    /// 写在它的 config 里。
    const SHARED_UI_PLUGIN: &str = "@deepseek-ai/dsh-cua";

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

    /// v0.1.101 接管后的托管块（2026-12-16 真机 web profile 的形态）：六个顶层条目，其中三个
    /// 带着抄自 rc.1 组合包的旧 inject；ui-cua 的 config 是用户自己的设置。
    const STANDALONE_BLOCK: &str = "- id: cua-provider-registry\n  name: '@deepseek-ai/dsh-computer-use'\n\
         - id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  config:\n    agentPreset: ptc\n\
         - id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  config:\n    enabled: true\n    blockSystemInput: false\n\
         - id: frame-forwarding\n  name: '@deepseek-ai/dsh-frame-forwarding'\n\
         - id: app-cast\n  name: '@deepseek-ai/dsh-app-cast'\n  inject: [cuaPreviewPreference]\n\
         - id: cua-animations\n  name: '@deepseek-ai/dsh-cua-animations'\n  inject: [cuaAnimationPreference]\n";

    /// 精简后：只剩用户自己的设置（ui-cua 的 config）。
    const TRIMMED_BLOCK: &str =
        "- id: ui-cua\n  name: '@deepseek-ai/dsh-cua'\n  config:\n    enabled: true\n    blockSystemInput: false\n";

    /// 自带运行时「在场」的最小假件（ready_root 只看三个文件）、已安装 dsh 的版本、组合包 patch；
    /// profile：`web`（清单还引用着组合包，块是 v0.1.99 时代的旧写法）、`fresh`（引用着组合包、
    /// 未托管）、`pruned`（v0.1.101 接管过：引用已摘、块是六条目形态）、`bare`（同 pruned，但块里
    /// 没有用户设置）、`plain`（没选过组合包）。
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
                r#"{"name":"@deepseek-ai/dsh","version":"0.3.0-rc.3"}"#,
            );
            mk(
                &data.join("node/node_modules/@deepseek-ai/dsh/node_modules/@deepseek-ai/dsh-cua-bundle/cordis.patch.yml"),
                BUNDLE_PATCH,
            );
            let profiles = data.join("home/profiles");
            let with_cua = r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-cua-bundle"]}}}"#;
            let no_cua = r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-web-app"]}}}"#;
            let old_body = format!(
                "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n  config:\n    agentPreset: ptc\n\
                 - id: ui-cua\n  name: '{SHARED_UI_PLUGIN}'\n  config:\n    enabled: true\n"
            );
            let bare_body = STANDALONE_BLOCK
                .replace("  config:\n    enabled: true\n    blockSystemInput: false\n", "");
            mk(&profiles.join("web/package.json"), with_cua);
            mk(&profiles.join("web/cordis.patch.yml"), &upsert_with(USER_PATCH, &old_body));
            mk(&profiles.join("fresh/package.json"), with_cua);
            mk(&profiles.join("fresh/cordis.patch.yml"), USER_PATCH);
            mk(&profiles.join("pruned/package.json"), no_cua);
            mk(&profiles.join("pruned/cordis.patch.yml"), &upsert_with(USER_PATCH, STANDALONE_BLOCK));
            mk(&profiles.join("bare/package.json"), no_cua);
            mk(&profiles.join("bare/cordis.patch.yml"), &upsert_with(USER_PATCH, &bare_body));
            mk(&profiles.join("plain/package.json"), r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base"]}}}"#);
            mk(&profiles.join("plain/cordis.patch.yml"), USER_PATCH);
        })
    }

    #[cfg(windows)]
    fn profile_patch(name: &str) -> String {
        std::fs::read_to_string(profiles_root().join(name).join("cordis.patch.yml")).unwrap()
    }

    #[cfg(windows)]
    fn profile_manifest(name: &str) -> String {
        std::fs::read_to_string(profiles_root().join(name).join("package.json")).unwrap()
    }

    /// 追加 / 原位替换 / 移除的往返：用户内容逐字节不动；重复执行不得产生第二个块；
    /// 空正文移除整块后文件回到原样；空文件与未收尾的文件都能处理；CRLF 跟随原有换行风格。
    #[test]
    fn upsert_remove_and_idempotence() {
        let body = STANDALONE_BLOCK;
        let with_block = upsert_with(USER_PATCH, &body);
        assert!(block_range(&with_block).is_some());
        assert!(with_block.starts_with(USER_PATCH.trim_end_matches('\n')), "用户内容必须原样保留在块之前");
        assert_eq!(with_block.matches(BEGIN).count(), 1);
        assert_eq!(with_block.matches(END).count(), 1);
        // 旧块被改动过也原位替换，不留残片
        let stale = with_block.replace("agentPreset: ptc", "agentPreset: other");
        assert_eq!(upsert_with(&stale, &body), with_block);
        // 空正文 = 移除整块：连同垫在块前的空行与块后的换行，文件回到原样
        assert_eq!(upsert_with(&with_block, ""), USER_PATCH);
        // 空文件与未收尾的文件
        let empty = upsert_with("", &body);
        assert!(block_range(&empty).is_some());
        assert_eq!(upsert_with(&empty, ""), "");
        let unterminated = " - id: ui-theme\n   name: \"x\"";
        let with_block = upsert_with(unterminated, &body);
        assert!(with_block.starts_with(" - id: ui-theme\n   name: \"x\"\n\n"), "先补齐行尾再空行隔开");
        assert_eq!(
            upsert_with(&with_block, ""),
            " - id: ui-theme\n   name: \"x\"\n",
            "移除时保留补齐的那个行尾"
        );
        // CRLF 文件同样处理，且块跟随原有换行风格
        let crlf = USER_PATCH.replace('\n', "\r\n");
        let with_block = upsert_with(&crlf, &body.replace('\n', "\r\n"));
        assert!(block_range(&with_block).is_some());
        assert!(!with_block.replace("\r\n", "").contains('\n'), "CRLF 文件不得混入裸 LF");
        assert_eq!(upsert_with(&with_block, ""), crlf);
    }

    #[test]
    fn block_is_a_trailing_yaml_comment_delimited_array_continuation() {
        let with_block = upsert_with(USER_PATCH, STANDALONE_BLOCK);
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
        let helper = upsert_with(USER_PATCH, STANDALONE_BLOCK);
        assert_eq!(overlay_mode(&helper), OverlayMode::Helper);
        // 插件页开关加在 helper 块的 cua-windows 条目上（setIn 只动 disabled，config 保留）
        let helper_toggled = helper.replace("  config:\n    agentPreset:", "  disabled: false\n  config:\n    agentPreset:");
        assert_eq!(overlay_mode(&helper_toggled), OverlayMode::Helper);
        // 精简后只剩 ui-cua 的用户设置：不再是 helper 块，refresh 不再碰它
        assert_eq!(overlay_mode(&upsert_with(USER_PATCH, TRIMMED_BLOCK)), OverlayMode::Default);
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

    /// 启动自检不得撤销用户改过的设置：ui-cua 的 config、各条目的 disabled、与上游不同的提供方
    /// config 原样保留；壳写的 inject 与和上游相同的提供方 config 不留；只剩 name 的条目删。
    #[test]
    fn trimmed_block_keeps_only_user_settings() {
        // 真机形态：键后有尾随空格、inject 的方括号里也有空格——排版归一，用户设置原样
        let messy = STANDALONE_BLOCK
            .replace("  config:\n", "  config: \n")
            .replace("inject: [cua", "inject: [ cua")
            .replace("Preference]\n", "Preference ]\n");
        assert_eq!(trimmed_block(&messy).as_deref(), Some(TRIMMED_BLOCK));
        assert_eq!(trimmed_block(TRIMMED_BLOCK).as_deref(), Some(TRIMMED_BLOCK), "已精简的块幂等");
        assert_eq!(trimmed_block("").as_deref(), Some(""));
        // v0.1.99 时代的旧块：cua-windows 带用户的启停、config 与上游相同；ui-cua 带用户的开关
        let old = format!(
            "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n  config:\n    agentPreset: ptc\n\
             - id: ui-cua\n  name: '{SHARED_UI_PLUGIN}'\n  config:\n    enabled: false\n"
        );
        let expected = format!(
            "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n\
             - id: ui-cua\n  name: '{SHARED_UI_PLUGIN}'\n  config:\n    enabled: false\n"
        );
        assert_eq!(trimmed_block(&old).as_deref(), Some(expected.as_str()));
        // 提供方 config 用户改过（多了键）：整段保留；alpha.3 时代的 helperPath 清掉
        let custom = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  inject: [cuaInputPreference]\n  config:\n    agentPreset: ptc\n    helperPath: 'C:\\old\\e.exe'\n    offerSkill: false\n";
        assert_eq!(
            trimmed_block(custom).as_deref(),
            Some("- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  config:\n    agentPreset: ptc\n    offerSkill: false\n")
        );
        // config 里只有壳抄的那份和 helperPath：清掉后什么都不剩，整条删
        let legacy = "- id: cua-windows\n  name: '@deepseek-ai/dsh-cua-windows'\n  config:\n    agentPreset: ptc\n    helperPath: 'C:\\old\\e.exe'\n";
        assert_eq!(trimmed_block(legacy).as_deref(), Some(""));
        // 用户关掉过投屏：inject 去掉，启停保留
        let off = STANDALONE_BLOCK.replace("  inject: [cuaPreviewPreference]\n", "  inject: [cuaPreviewPreference]\n  disabled: true\n");
        let expected = format!(
            "{TRIMMED_BLOCK}- id: app-cast\n  name: '@deepseek-ai/dsh-app-cast'\n  disabled: true\n"
        );
        assert_eq!(trimmed_block(&off).as_deref(), Some(expected.as_str()));
    }

    /// 不是壳写的东西不动：不认识的条目 id 原样保留（连 inject）；嵌在列表里的条目、带嵌套
    /// insert 的块、没有 id 的条目——拿不准，返回 None。CRLF 文件的换行风格不变。
    #[test]
    fn trimmed_block_leaves_what_it_does_not_recognize() {
        let foreign = format!("{STANDALONE_BLOCK}- id: mine\n  name: 'other'\n  inject: [cuaEnabled]\n");
        let expected = format!("{TRIMMED_BLOCK}- id: mine\n  name: 'other'\n  inject: [cuaEnabled]\n");
        assert_eq!(trimmed_block(&foreign).as_deref(), Some(expected.as_str()));
        assert_eq!(trimmed_block("- insert:\n    - id: cua-windows\n      name: 'x'\n"), None, "嵌套 insert 不是壳写过的形态");
        assert_eq!(trimmed_block("- whatever\n"), None, "没有 id");
        let misplaced = STANDALONE_BLOCK.replace("\n  name: '@deepseek-ai/dsh-cua'\n  config:", "\n name: '@deepseek-ai/dsh-cua'\n  config:");
        assert_eq!(trimmed_block(&misplaced), None, "子行缩进不足 2：嵌在列表里");
        let crlf = STANDALONE_BLOCK.replace('\n', "\r\n");
        let expected = TRIMMED_BLOCK.replace('\n', "\r\n");
        assert_eq!(trimmed_block(&crlf).as_deref(), Some(expected.as_str()));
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
        // 带托管块的 profile：只看标记在不在
        assert!(managed_block_profiles_under(&dir).is_empty());
        std::fs::write(dir.join("plain/cordis.patch.yml"), format!("{USER_PATCH}\n{BEGIN}\n- id: x\n{END}\n")).unwrap();
        std::fs::write(dir.join("broken/cordis.patch.yml"), USER_PATCH).unwrap();
        assert_eq!(managed_block_profiles_under(&dir), vec!["plain".to_string()]);
        assert!(managed_block_profiles_under(&dir.join("nope")).is_empty());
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
        assert_eq!(upsert_with(&hand_written, STANDALONE_BLOCK), hand_written, "不得改动非壳写入的条目");
        assert!(block_range(&hand_written).is_none());
    }

    /// 组合包被上游移除（dsh 0.3.0-rc.2 起）后的启动自检：电脑操作托管块精简为只留用户设置——
    /// 清单里已不引用组合包的 profile（v0.1.101 接管过的真实情形）同样处理，块里什么都不剩的
    /// 整块移除；仍引用着组合包的 profile（托管与否）清单里的失效引用摘除；幂等；没选过组合包、
    /// 没有块的 profile 不动。
    #[cfg(windows)]
    #[test]
    fn migrate_bundle() {
        const NAME: &str = "cua_provider::tests::migrate_bundle";
        let Some(_) = isolated_cua_setup(NAME) else {
            return;
        };
        // rc.2 起的世界：组合包不在位、注册器包在位
        let modules = runtime::dsh_package_dir().unwrap().join("node_modules");
        std::fs::remove_dir_all(modules.join(CUA_BUNDLE).canonicalize().unwrap()).unwrap();
        std::fs::create_dir_all(modules.join(COMPUTER_USE_PLUGIN)).unwrap();
        assert!(bundle_retired(), "前提：判定为组合包已移除");

        let notes = refresh_managed_blocks();

        // pruned：引用早已摘过（不在 target_profiles 里），块照样精简——旧 inject 覆盖全部去掉，
        // ui-cua 的用户设置保留，用户内容逐字节不动
        let text = profile_patch("pruned");
        assert_eq!(block_body(&text), Some(TRIMMED_BLOCK));
        assert!(text.starts_with(USER_PATCH), "用户内容逐字节不动");
        assert!(std::fs::read_to_string(profiles_root().join("pruned/package.json")).unwrap().contains("dsh-web-app"));
        // bare：块里没有用户设置 → 整块移除，文件回到原样
        assert_eq!(profile_patch("bare"), USER_PATCH);
        // web：旧写法的块——启停保留、与上游相同的提供方 config 不留；清单里的失效引用摘除
        let text = profile_patch("web");
        let expected = format!(
            "- id: cua-windows\n  name: '{WINDOWS_PLUGIN}'\n  disabled: true\n\
             - id: ui-cua\n  name: '{SHARED_UI_PLUGIN}'\n  config:\n    enabled: true\n"
        );
        assert_eq!(block_body(&text).as_deref(), Some(expected.as_str()));
        assert!(!profile_manifest("web").contains("dsh-cua-bundle"), "引用着组合包的 profile：摘除");
        // fresh：没有块，只摘引用；patch 不动
        assert!(!profile_manifest("fresh").contains("dsh-cua-bundle"), "没托管的也摘");
        assert_eq!(profile_patch("fresh"), USER_PATCH);
        // plain：没选过组合包、没有块 → 什么都不动
        assert_eq!(profile_patch("plain"), USER_PATCH);
        assert_eq!(
            profile_manifest("plain"),
            r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base"]}}}"#
        );
        // 提示：三个块各一条；引用摘除两条（还引用着组合包的 web 与 fresh）
        assert!(notes.iter().any(|n| n.starts_with("pruned：") && n.contains("精简") && n.contains("原样保留")), "{notes:?}");
        assert!(notes.iter().any(|n| n.starts_with("bare：") && n.contains("移除")), "{notes:?}");
        assert!(notes.iter().any(|n| n.starts_with("web：") && n.contains("精简")), "{notes:?}");
        let pruned_notes: Vec<&String> = notes.iter().filter(|n| n.contains("已摘除")).collect();
        assert_eq!(pruned_notes.len(), 2, "{notes:?}");
        assert!(
            pruned_notes.iter().all(|n| n.starts_with("web：") || n.starts_with("fresh：")),
            "{notes:?}"
        );
        assert_eq!(notes.len(), 5, "不多不少：{notes:?}");
        // 再跑一轮：没有提示、不写盘
        let before: Vec<String> = ["web", "fresh", "pruned", "bare", "plain"]
            .iter()
            .flat_map(|p| [profile_patch(p), profile_manifest(p)])
            .collect();
        assert!(refresh_managed_blocks().is_empty(), "已迁移：不再有提示");
        let after: Vec<String> = ["web", "fresh", "pruned", "bare", "plain"]
            .iter()
            .flat_map(|p| [profile_patch(p), profile_manifest(p)])
            .collect();
        assert_eq!(before, after, "已迁移：不写盘");
    }
}
