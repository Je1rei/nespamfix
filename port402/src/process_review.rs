//! Manual disconnection is evaluated by the worker that owns the tunnel.
//! This list is a transient view. Never write these names into routing/WFP.
use super::{Image, Res, image, local_image, read_pinned, root, snapshot};
use crate::selection::{Mode, Plan};
use crate::tunnel::{GuardSnapshot, UNREADABLE};
use std::collections::{HashMap, HashSet};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    Networking::WinSock::{AF_INET, AF_INET6},
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::Threading::*,
};

const UNKNOWN: &str = "Не удалось проверить процессы. Защита не изменена. Обновите список.";
const CHANGED: &str = "Подключение изменилось. Проверьте список ещё раз.";
const NO_CLOSE: &str =
    "Не удалось подтвердить завершение. Закройте приложение вручную и обновите список.";
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Id {
    pub pid: u32,
    pub born: u64,
    pub path: String,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub id: Id,
    pub name: String,
    pub family: String,
    pub required: bool,
}
/// A child may predate the main executable in the snapshot. Prefer the
/// program matching the family, never an unrelated install with the same name.
pub(crate) fn family_icon_path(rows: &[Row]) -> &str {
    let Some(first) = rows.first() else { return ""; };
    let main = rows.iter().find(|row| {
        std::path::Path::new(&row.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(&first.family))
    });
    &main.unwrap_or(first).id.path
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub pid: u32,
    pub depth: usize,
}
struct Live {
    id: Id,
    parent: u32,
    name: String,
}
impl Live {
    fn new(pid: u32, parent: u32, name: String, img: Image) -> Self {
        Self {
            id: Id {
                pid,
                born: img.born,
                path: img.path,
            },
            parent,
            name,
        }
    }
    fn blocked(&self) -> bool {
        let file = self.name.to_ascii_lowercase();
        let path = self.id.path.to_lowercase();
        self.id.pid <= 4
            || self.id.pid == std::process::id()
            || self.id.born == 0
            || local_image(&self.id.path).is_none()
            || std::env::var("SystemRoot").map_or(true, |dir| {
                path.starts_with(&format!("{}\\", dir.to_lowercase()))
            })
            || matches!(
                file.as_str(),
                "nespamfix.exe"
                    | "nespam402.exe"
                    | "nespamfixvpnrelay.exe"
                    | "nespamfixvpnguard.exe"
                    | "nespamfixbypass.exe"
                    | "rust402guard.exe"
                    | "rust402relay.exe"
                    | "rust402bind.exe"
                    | "winws.exe"
                    | "winws2.exe"
                    | "explorer.exe"
                    | "csrss.exe"
                    | "winlogon.exe"
                    | "dwm.exe"
                    | "sihost.exe"
                    | "taskhostw.exe"
                    | "codex-windows-sandbox-service.exe"
                    | "xray.exe"
                    | "tgwsproxy.exe"
                    | "tg-ws-proxy.exe"
            )
    }
    fn assistant(&self) -> Option<&'static str> {
        let s = self.id.path.to_lowercase();
        match self.name.to_ascii_lowercase().as_str() {
            "codex.exe"
            | "codex-sandbox.exe"
            | "codex-windows-sandbox.exe"
            | "codex-windows-sandbox-setup.exe"
            | "codex-command-runner.exe"
            | "codex-code-mode-host.exe"
            | "codex-computer-use.exe"
            | "codex-computer-use-swift.exe"
            | "codex-app-server.exe" => Some("Codex"),
            "chatgpt.exe" => Some("ChatGPT"),
            "claude.exe" => Some("Claude"),
            _ if s.contains(r"\windowsapps\openai.codex_") => Some("Codex"),
            _ if s.contains(r"\windowsapps\openai.chatgpt-desktop_") => Some("ChatGPT"),
            _ if s.contains(r"\windowsapps\claude_")
                || s.contains(r"\windowsapps\anthropic.claude_") =>
            {
                Some("Claude")
            }
            _ => None,
        }
    }
}
/// Match helpers against kernel image names with the same handle that
/// supplied the creation time and path. A common basename never opts a
/// different installation into the set of processes eligible for closure.
pub(crate) fn identify(entry: &super::Entry, rules: &GuardSnapshot) -> Option<(Image, bool)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.pid);
        if handle.is_null() {
            return None;
        }
        let _owned = OwnedHandle::from_raw_handle(handle);
        let img = read_pinned(handle, &entry.name)?;
        let mut path = vec![0u16; 32768];
        let mut n = path.len() as u32;
        if QueryFullProcessImageNameW(handle, PROCESS_NAME_NATIVE, path.as_mut_ptr(), &mut n) == 0 {
            return None;
        }
        let native = String::from_utf16(&path[..n as usize]).ok()?;
        Some((img, rules.covers_native(&native)))
    }
}
fn live(strict: Option<&Plan>, held: Option<&GuardSnapshot>) -> Res<(Vec<Live>, Vec<String>)> {
    let sid = crate::diagnostics::session(std::process::id()).ok_or(UNKNOWN)?;
    let entries = snapshot()?;
    let mut found = Vec::new();
    let mut unknown = Vec::new();
    let mut exact = Vec::new();
    for e in entries {
        if e.pid <= 4 {
            continue;
        }
        let named = held.is_some_and(|s| s.named(&e.name));
        let helper = held.filter(|s| s.possible_helper(&e.name));
        let mine = crate::diagnostics::session(e.pid) == Some(sid);
        if !mine && !named && helper.is_none() {
            continue;
        }
        let identity = if let Some(s) = helper {
            identify(&e, s)
        } else {
            image(&e).map(|im| (im, false))
        };
        if let Some((im, matches)) = identity {
            if !mine {
                if named || matches {
                    return Err("Защищённое приложение запущено в другом сеансе Windows. Блокировка сохранена.".into());
                }
                continue;
            }
            if matches {
                exact.push(im.path.clone());
            }
            let item = Live::new(e.pid, e.parent, e.name, im);
            if (named || matches) && item.blocked() {
                return Err(
                    "Защищённый процесс нельзя закрыть из этого окна. Блокировка сохранена.".into(),
                );
            }
            found.push(item)
        } else if named
            || helper.is_some()
            || strict.is_some_and(|p| {
                p.mode == Mode::OnlySelected
                    && p.applications
                        .iter()
                        .any(|n| n.to_lowercase() == e.name.to_lowercase())
            })
        {
            unknown.push(e.pid)
        }
    }
    if !unknown.is_empty() && snapshot()?.iter().any(|e| unknown.contains(&e.pid)) {
        return Err(UNKNOWN.into());
    }
    Ok((found, exact))
}
fn network() -> Res<HashSet<u32>> {
    let mut list = HashSet::new();
    for family in [AF_INET, AF_INET6] {
        if !crate::connections::table(family, false, |pid, _, remote| {
            if matches!(remote, Some((1..=u16::MAX, false))) {
                list.insert(pid);
            }
        }) {
            return Err(UNKNOWN.into());
        }
    }
    Ok(list)
}
fn ancestors<'a>(item: &'a Live, lookup: &HashMap<u32, &'a Live>) -> Vec<&'a Live> {
    let mut node = item;
    let mut chain = vec![item];
    for _ in 0..64 {
        let Some(&next) = lookup.get(&node.parent) else {
            break;
        };
        if next.id.born >= node.id.born
            || !root(&next.id.path).is_some_and(|dir| item.id.path.to_lowercase().starts_with(&dir))
        {
            break;
        }
        chain.push(next);
        node = next;
    }
    chain
}
fn grouped(name: &str, items: &[Live]) -> Vec<Node> {
    let all = items
        .iter()
        .map(|p| (p.id.pid, p))
        .collect::<HashMap<_, _>>();
    let mut nodes = vec![];
    for item in items {
        let chain = ancestors(item, &all);
        let Some(depth) = chain
            .iter()
            .rposition(|p| p.name.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        let order = chain[..=depth]
            .iter()
            .rev()
            .map(|p| (p.id.born, p.id.pid))
            .collect::<Vec<_>>();
        nodes.push((
            order,
            Node {
                name: item.name.clone(),
                pid: item.id.pid,
                depth,
            },
        ))
    }
    nodes.sort_by(|a, b| a.0.cmp(&b.0));
    nodes.into_iter().map(|(_, n)| n).collect()
}
pub fn details(name: &str) -> Res<Vec<Node>> {
    if !crate::selection::app_name(name) {
        return Err(UNKNOWN.into());
    }
    Ok(grouped(name, &live(None, None)?.0))
}
fn classify(policy: &Plan, items: &[Live], connected: &HashSet<u32>) -> Vec<Row> {
    let all = items
        .iter()
        .filter(|p| !p.blocked())
        .map(|p| (p.id.pid, p))
        .collect::<HashMap<_, _>>();
    let apps = policy
        .applications
        .iter()
        .map(|s| s.to_lowercase())
        .collect::<HashSet<_>>();
    let paths = policy
        .protected_paths
        .iter()
        .chain(&policy.learned)
        .map(|s| s.to_lowercase())
        .collect::<HashSet<_>>();
    let mut rows = Vec::new();
    for &item in all.values() {
        let chain = ancestors(item, &all);
        let assistant = chain.iter().find_map(|p| p.assistant());
        let selected = chain.iter().any(|p| {
            apps.contains(&p.name.to_lowercase()) || paths.contains(&p.id.path.to_lowercase())
        }) || assistant
            .is_some_and(|a| apps.contains(&format!("{}.exe", a.to_lowercase())));
        if policy.mode == Mode::OnlySelected && !selected
            || policy.mode == Mode::ExceptSelected && selected
        {
            continue;
        }
        let required = policy.mode == Mode::OnlySelected || assistant.is_some();
        if !required && !connected.contains(&item.id.pid) {
            continue;
        }
        let family = assistant.unwrap_or_else(|| {
            let exe = &chain.last().unwrap().name;
            &exe[..exe.len() - 4]
        });
        rows.push(Row {
            id: item.id.clone(),
            name: item.name.clone(),
            family: family.to_owned(),
            required,
        })
    }
    rows.sort_by_cached_key(|r| (!r.required, r.family.to_lowercase(), r.id.born, r.id.pid));
    rows
}
pub fn read(policy: &Plan) -> Res<Vec<Row>> {
    read_effective(policy, None)
}
fn read_effective(policy: &Plan, held: Option<&GuardSnapshot>) -> Res<Vec<Row>> {
    let (items, exact) = live(Some(policy), held)?;
    let mut effective = policy.clone();
    effective.learned.extend(exact);
    let sockets = if policy.mode == Mode::OnlySelected {
        HashSet::new()
    } else {
        network()?
    };
    Ok(classify(&effective, &items, &sockets))
}

// Handles and both backing buffers stay alive until EqualSid returns.
fn same_owner(handle: HANDLE) -> bool {
    fn owner(h: HANDLE) -> Option<Vec<u64>> {
        unsafe {
            let mut token = std::ptr::null_mut();
            if OpenProcessToken(h, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let _token = OwnedHandle::from_raw_handle(token);
            let mut size = 0;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut size);
            if !(std::mem::size_of::<TOKEN_USER>()..=65536).contains(&(size as usize)) {
                return None;
            }
            let mut memory = vec![0u64; (size as usize).div_ceil(8)];
            if GetTokenInformation(
                token,
                TokenUser,
                memory.as_mut_ptr().cast(),
                size,
                &mut size,
            ) == 0
            {
                return None;
            }
            Some(memory)
        }
    }
    unsafe {
        let (Some(a), Some(b)) = (owner(handle), owner(GetCurrentProcess())) else {
            return false;
        };
        let ia = &*a.as_ptr().cast::<TOKEN_USER>();
        let ib = &*b.as_ptr().cast::<TOKEN_USER>();
        EqualSid(ia.User.Sid, ib.User.Sid) != 0
    }
}
/// Called only for an explicitly checked row after the separate confirmation.
/// Pin first. Never kill a process tree or reopen a PID after validation.
fn close_one(item: &Row) -> bool {
    let Id { pid, born, path } = &item.id;
    if *pid <= 4 || *pid == std::process::id() || *born == 0 {
        return false;
    }
    let Some(sid) = crate::diagnostics::session(std::process::id()) else {
        return false;
    };
    unsafe {
        let h = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            0,
            *pid,
        );
        if h.is_null() {
            return false;
        }
        let _h = OwnedHandle::from_raw_handle(h);
        let Some(img) = read_pinned(h, &item.name) else {
            return false;
        };
        if img.born != *born
            || &img.path != path
            || Live::new(*pid, 0, item.name.clone(), img).blocked()
        {
            return false;
        }
        let mut critical = 1;
        if crate::diagnostics::session(*pid) != Some(sid)
            || IsProcessCritical(h, &mut critical) == 0
            || critical != 0
            || !same_owner(h)
        {
            return false;
        }
        if WaitForSingleObject(h, 0) == WAIT_OBJECT_0 {
            return true;
        }
        TerminateProcess(h, 1) != 0 && WaitForSingleObject(h, 1500) == WAIT_OBJECT_0
    }
}
/// Only identities displayed in a dedicated foreground confirmation are eligible.
/// A newly opened instance, an unrelated installation or a different login is not.
pub(crate) fn scenario_rows(which: &crate::scenario::Watch) -> Res<Vec<Row>> {
    if crate::updates::isolated_guest() {
        return Ok(Vec::new());
    }
    let Some(sid) = crate::diagnostics::session(std::process::id()) else {
        return Err(UNKNOWN.into());
    };
    let mut list = Vec::new();
    for entry in snapshot()? {
        if entry.pid <= 4
            || entry.pid == std::process::id()
            || !entry.name.eq_ignore_ascii_case(which.file())
            || crate::diagnostics::session(entry.pid) != Some(sid)
        {
            continue;
        }
        let Some(img) = image(&entry) else { continue };
        if !which.matches(&img.path) {
            continue;
        }
        let item = Live::new(entry.pid, entry.parent, entry.name, img);
        if item.blocked() || item.assistant().is_some() {
            continue;
        }
        list.push(Row {
            id: item.id,
            name: item.name,
            family: which.file().to_owned(),
            required: false,
        });
    }
    list.sort_by_key(|r| std::cmp::Reverse(r.id.born));
    Ok(list)
}
pub(crate) fn close_confirmed_scenario(
    which: &crate::scenario::Watch,
    confirmed: Vec<Row>,
) -> Res<usize> {
    let now = scenario_rows(which)?;
    if now.iter().any(|r| !confirmed.iter().any(|c| c.id == r.id)) {
        return Err("Список процессов изменился. Закрытие программы отменено".into());
    }
    let count = now.len();
    for row in &now {
        if !close_one(row) && snapshot()?.iter().any(|e| e.pid == row.id.pid) {
            return Err(
                "Закройте приложение вручную. Не удалось завершить все выбранные процессы".into(),
            );
        }
    }
    Ok(count)
}
/// Treat a partially selected group like the WPF three-state header.
/// Selection uses the same identities as the review worker, including creation time.
pub(crate) fn toggle_family(rows: &[Row], family: &str, selected: &mut HashSet<Id>) {
    let members = rows
        .iter()
        .filter(|r| r.family.eq_ignore_ascii_case(family));
    let clear = members.clone().all(|r| selected.contains(&r.id));
    for r in members {
        if clear {
            selected.remove(&r.id);
        } else {
            selected.insert(r.id.clone());
        }
    }
}
pub enum Action {
    Inspect,
    Keep,
    End(Vec<Id>),
    Proceed(Vec<Id>),
}
pub struct Request {
    pub epoch: u64,
    pub active: bool,
    pub action: Action,
}
#[derive(Default)]
pub struct Report {
    pub rows: Vec<Row>,
    pub awaiting_exit: bool,
    pub epoch: u64,
    pub active: bool,
    pub held: bool,
    pub message: String,
}
pub enum Decision {
    Show(Report),
    Stop { release: bool },
}
fn decide(
    policy: Option<&Plan>,
    epoch: u64,
    active: bool,
    held: bool,
    request: Request,
    mut sample: impl FnMut(&Plan) -> Res<Vec<Row>>,
    mut close: impl FnMut(&Row) -> bool,
) -> Res<Decision> {
    let inspect = matches!(request.action, Action::Inspect);
    if request.active != active || (!inspect && request.epoch != epoch) || (!active && !held) {
        return Err(CHANGED.into());
    }
    if matches!(request.action, Action::Keep) {
        if !active || !held || !policy.is_some_and(Plan::guarded) {
            return Err(CHANGED.into());
        }
        return Ok(Decision::Stop { release: false });
    }
    if (active || held) && policy.is_none() {
        return Err(UNREADABLE.into());
    }
    let mut report = Report {
        epoch,
        active,
        held,
        ..Default::default()
    };
    if let Some(policy) = policy {
        report.rows = sample(policy)?;
    }
    match request.action {
        Action::Inspect => (),
        Action::Keep => unreachable!(),
        Action::End(selected) => {
            let plan = policy.ok_or(CHANGED)?;
            let picked = selected.iter().collect::<HashSet<_>>();
            if picked.is_empty() || picked.len() != selected.len() {
                return Err("Проверьте выбранные процессы".into());
            }
            let mut chosen = report
                .rows
                .iter()
                .filter(|r| picked.contains(&r.id))
                .collect::<Vec<_>>();
            chosen.sort_by_key(|r| std::cmp::Reverse((r.id.born, r.id.pid)));
            if chosen.len() != selected.len() {
                report.message = "Список изменился. Проверьте выбор.".into()
            } else {
                let mut ok = true;
                for item in chosen {
                    ok &= close(item);
                }
                report.rows = sample(plan)?;
                report.message = if !ok || report.rows.iter().any(|r| picked.contains(&r.id)) {
                    NO_CLOSE.into()
                } else {
                    "Список обновлён. Проверьте оставшиеся приложения.".into()
                }
            }
            // Ending checked rows never also disconnects.
        }
        Action::Proceed(previous) => {
            if report.rows.iter().any(|r| r.required) {
                report.message = "Сначала закройте обязательные процессы.".into()
            } else if report.rows.iter().any(|r| !previous.contains(&r.id)) {
                report.message = "Появились новые процессы. Проверьте список.".into()
            } else {
                return Ok(Decision::Stop { release: held });
            }
        }
    }
    Ok(Decision::Show(report))
}
/// Kept exclusively in the tunnel worker. The UI never serializes or
/// supplies the policy against which a release is authorized.
#[derive(Default)]
pub struct Gate {
    reviewed: Option<(u64, GuardSnapshot)>,
    pending: HashMap<Id, u64>,
}
impl Gate {
    fn observe(&mut self, epoch: u64, inspect: bool, current: GuardSnapshot) -> Res<()> {
        if inspect {
            self.reviewed = Some((epoch, current));
        } else if !self
            .reviewed
            .as_ref()
            .is_some_and(|(e, s)| *e == epoch && *s == current)
        {
            self.reviewed = None;
            return Err(CHANGED.into());
        }
        Ok(())
    }
    pub fn check(&mut self, active: Option<&Plan>, epoch: u64, request: Request) -> Res<Decision> {
        let inspect = matches!(request.action, Action::Inspect);
        if inspect {
            self.reviewed = None;
        }
        self.observe(epoch, inspect, GuardSnapshot::read()?)?;
        let current = &self.reviewed.as_ref().ok_or(CHANGED)?.1;
        let policy = current.review_plan(active)?;
        // An optional application's last socket can disappear while the app
        // is still running. Neither that nor an inaccessible PID proves exit.
        let pending = &mut self.pending;
        pending.retain(|_, e| *e == epoch);
        if !pending.is_empty() {
            let entries = snapshot()?;
            pending.retain(|id, _| {
                entries.iter().find(|p| p.pid == id.pid).is_some_and(|p| {
                    image(p).is_none_or(|img| img.born == id.born && img.path == id.path)
                })
            });
        }
        let request = if !pending.is_empty() && matches!(request.action, Action::Proceed(_)) {
            Request {
                action: Action::Inspect,
                ..request
            }
        } else {
            request
        };
        let mut result = decide(
            policy.as_ref(),
            epoch,
            active.is_some(),
            current.held(),
            request,
            |p| read_effective(p, current.held().then_some(current)),
            |row| {
                let ok = close_one(row);
                if ok {
                    pending.remove(&row.id);
                } else {
                    pending.insert(row.id.clone(), epoch);
                }
                ok
            },
        );
        if let Ok(Decision::Show(r)) = &mut result
            && !pending.is_empty()
        {
            r.awaiting_exit = true;
            r.message = NO_CLOSE.into();
        }
        if result.is_err() {
            self.reviewed = None;
        }
        result
    }
    #[cfg(not(test))]
    pub fn release(&mut self, active: Option<&Plan>, epoch: u64) -> Res<()> {
        let (old, confirmed) = self.reviewed.take().ok_or(CHANGED)?;
        if old != epoch || !confirmed.held() {
            return Err(CHANGED.into());
        }
        let policy = confirmed.review_plan(active)?.ok_or(UNREADABLE)?;
        // A new helper may have appeared during shutdown of the VPN. The
        // native conditional delete then rechecks the revision atomically.
        if read_effective(&policy, Some(&confirmed))?
            .iter()
            .any(|r| r.required)
        {
            return Err("Появилось защищённое приложение. Блокировка сохранена.".into());
        }
        confirmed.release_reviewed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str, pid: u32, parent: u32, born: u64) -> Live {
        Live::new(
            pid,
            parent,
            name.to_string(),
            Image {
                born,
                path: format!("C:\\Rust\\Example\\{name}"),
            },
        )
    }
    fn only() -> Plan {
        Plan {
            mode: Mode::OnlySelected,
            applications: vec!["UserApp.exe".into()],
            ..Plan::default()
        }
    }
    #[test]
    fn app_and_its_helpers_only() {
        let mut list = vec![
            sample("UserApp.exe", 113, 1, 1),
            sample("child.exe", 114, 113, 2),
            sample("helper.exe", 115, 114, 3),
            sample("Early.exe", 116, 113, 1),
            sample("elsewhere.exe", 117, 113, 2),
            sample("child.exe", 118, 2, 7),
        ];
        list[4].id.path = r"C:\NotPartOfApp\elsewhere.exe".into();
        let nodes = grouped("userapp.exe", &list);
        assert_eq!(
            nodes.iter().map(|n| (n.pid, n.depth)).collect::<Vec<_>>(),
            vec![(113, 0), (114, 1), (115, 2)]
        );
        let network = HashSet::from([113, 114, 115, 116, 117, 118]);
        let v = classify(&only(), &list, &network);
        assert_eq!(v.len(), 3);
        assert!(v.iter().all(|r| r.required && r.family == "UserApp"));
        let except = Plan {
            mode: Mode::ExceptSelected,
            ..only()
        };
        let v = classify(&except, &list, &network);
        assert_eq!(v.len(), 3);
        assert!(v.iter().all(|r| !r.required && r.id.pid >= 116));
        let mut plan = only();
        plan.learned.push(list[2].id.path.clone());
        list.remove(1);
        assert!(
            classify(&plan, &list, &HashSet::new())
                .iter()
                .any(|r| r.id.pid == 115)
        );
    }
    #[test]
    fn full_tunnel_never_lists_system_or_other_clients() {
        let mut list = vec![
            sample("ChatGPT.exe", 81, 1, 6),
            sample("Code.exe", 82, 1, 5),
            sample("winws2.exe", 83, 1, 4),
            sample("explorer.exe", 84, 1, 3),
            sample("nespam402.exe", 85, 1, 4),
            sample("chrome.exe", 86, 1, 9),
            sample("backup.exe", 87, 1, 1),
            sample("node.exe", 88, 2, 7),
        ];
        list[6].id.path = format!(
            "{}\\System32\\backup.exe",
            std::env::var("SystemRoot").unwrap()
        );
        list[7].id.path = r"C:\Program Files\WindowsApps\OpenAI.Codex_1\bin\node.exe".into();
        let network = HashSet::from([82, 83, 84, 85, 87]);
        let rows = classify(&Plan::default(), &list, &network);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].required && rows[1].required && !rows[2].required);
        let except = Plan {
            mode: Mode::ExceptSelected,
            applications: vec!["chatgpt.exe".into(), "Codex.exe".into()],
            ..Plan::default()
        };
        assert_eq!(classify(&except, &list, &network).len(), 1);
    }
    fn ask(action: Action) -> Request {
        Request {
            epoch: 7,
            active: true,
            action,
        }
    }
    fn check_rows(rows: Vec<Row>, a: Action) -> Res<Decision> {
        decide(
            Some(&only()),
            7,
            true,
            true,
            ask(a),
            |_| Ok(rows.clone()),
            |_| panic!("No implicit closing"),
        )
    }
    #[test]
    fn new_pid_new_session_and_unreadable_snapshot_keep_connection() {
        let mut rows = classify(
            &only(),
            &[sample("UserApp.exe", 119, 10, 9)],
            &HashSet::new(),
        );
        let id = rows[0].id.clone();
        assert!(matches!(
            check_rows(rows.clone(), Action::Proceed(vec![id.clone()])),
            Ok(Decision::Show(_))
        ));
        assert!(matches!(
            check_rows(rows.clone(), Action::Keep),
            Ok(Decision::Stop { release: false })
        ));
        rows[0].required = false;
        assert!(matches!(
            check_rows(rows.clone(), Action::Proceed(vec![id.clone()])),
            Ok(Decision::Stop { release: true })
        ));
        rows[0].id.born += 1;
        for a in [
            Action::Proceed(vec![id.clone()]),
            Action::End(vec![id.clone()]),
            Action::Inspect,
        ] {
            assert!(matches!(check_rows(rows.clone(), a), Ok(Decision::Show(_))));
        }
        for a in [Action::Keep, Action::Proceed(vec![]), Action::End(vec![id])] {
            assert!(
                decide(
                    Some(&only()),
                    8,
                    true,
                    true,
                    ask(a),
                    |_| panic!(),
                    |_| panic!()
                )
                .is_err()
            )
        }
        assert!(
            decide(
                Some(&only()),
                7,
                true,
                true,
                ask(Action::Proceed(vec![])),
                |_| Err("no snapshot".into()),
                |_| panic!()
            )
            .is_err()
        );
        assert!(
            decide(
                Some(&only()),
                7,
                true,
                false,
                ask(Action::Keep),
                |_| panic!(),
                |_| panic!()
            )
            .is_err()
        );
        let req = Request {
            active: false,
            epoch: 7,
            action: Action::Proceed(vec![]),
        };
        assert!(matches!(
            decide(
                Some(&only()),
                7,
                false,
                true,
                req,
                |_| Ok(vec![]),
                |_| panic!()
            ),
            Ok(Decision::Stop { release: true })
        ));
    }
    #[test]
    fn review_icon_uses_the_main_executable_from_this_group() {
        let row = |name: &str, pid| Row {
            id: Id { pid, born: 1, path: format!(r"C:\Apps\{name}") },
            family: "Codex".into(),
            name: name.into(),
            required: true,
        };
        let rows = [row("codex-command-runner.exe", 20), row("CODEX.exe", 21)];
        assert_eq!(family_icon_path(&rows), rows[1].id.path);
        assert_eq!(family_icon_path(&rows[..1]), rows[0].id.path);
        assert_eq!(family_icon_path(&[]), "");
    }

    #[test]
    fn review_family_tri_state_is_scoped_and_uses_creation_time() {
        let row = |family: &str, pid, born| Row {
            id: Id {
                pid,
                born,
                path: format!("{}.exe", family),
            },
            name: family.into(),
            family: family.into(),
            required: true,
        };
        let mut rows = (1..=49)
            .map(|p| row("Browser", p, p as u64))
            .collect::<Vec<_>>();
        let extra = row("Other", 100, 10);
        let mut selected = HashSet::from([extra.id.clone(), rows[1].id.clone()]);
        rows.push(extra.clone());
        toggle_family(&rows, "browser", &mut selected);
        assert_eq!(selected.len(), 50);
        toggle_family(&rows, "Browser", &mut selected);
        assert_eq!(selected, HashSet::from([extra.id]));
        let mut stale = rows[0].id.clone();
        stale.born += 1;
        selected.insert(stale.clone());
        toggle_family(&rows, "Browser", &mut selected);
        toggle_family(&rows, "Browser", &mut selected);
        assert!(selected.contains(&stale));
    }
    #[test]
    fn ending_is_never_permission_to_disconnect() {
        let mut rows = classify(
            &only(),
            &[sample("UserApp.exe", 119, 10, 9)],
            &HashSet::new(),
        );
        let id = rows[0].id.clone();
        let mut closed = 0;
        let reply = decide(
            Some(&only()),
            7,
            true,
            true,
            ask(Action::End(vec![id])),
            |_| Ok(std::mem::take(&mut rows)),
            |_| {
                closed += 1;
                true
            },
        )
        .unwrap();
        assert_eq!(closed, 1);
        assert!(matches!(reply,Decision::Show(r) if r.rows.is_empty()))
    }
    #[test]
    fn held_without_a_policy_never_grants_release() {
        for action in [Action::Inspect, Action::Proceed(vec![]), Action::Keep] {
            let req = Request {
                epoch: 7,
                active: false,
                action,
            };
            assert!(decide(None, 7, false, true, req, |_| panic!(), |_| panic!()).is_err());
        }
    }
    #[test]
    fn changes_to_rule_ids_invalidate_confirmation_even_for_the_same_application() {
        let sample = |id| {
            GuardSnapshot::decode(crate::tunnel::guard_policy::example(
                id,
                r"\UserApp.exe",
                "",
            ))
            .unwrap()
        };
        let mut gate = Gate::default();
        assert!(gate.observe(8, false, sample(1)).is_err());
        gate.observe(8, true, sample(1)).unwrap();
        gate.observe(8, false, sample(1)).unwrap();
        assert!(gate.observe(8, false, sample(8)).is_err());
        assert!(gate.observe(8, false, sample(1)).is_err());
        gate.observe(8, true, sample(1)).unwrap();
        assert!(gate.observe(9, false, sample(1)).is_err());
    }
    fn scratch() -> std::path::PathBuf {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        assert!(dir.parent().unwrap().ends_with("NespamfixRustLab"));
        let leaf = dir.file_name().unwrap().to_string_lossy();
        assert!(
            leaf.starts_with("Rust406UpdatesEngineReview")
                || leaf.starts_with("Rust406UpdatesViewReview")
        );
        dir
    }
    #[test]
    #[ignore = "Short-lived UI and process identity sample in the isolated VM only"]
    fn vm_sleeper() {
        let dir = scratch().join("ReviewExamples");
        let this = std::env::current_exe().unwrap();
        assert_eq!(this.parent(), Some(dir.as_path()));
        let mut child = if this.ends_with("Sample406.exe") {
            let sub = std::process::Command::new(dir.join("SampleHelper406.exe"))
                .args([
                    "--ignored",
                    "--exact",
                    "processes::review::tests::vm_sleeper",
                ])
                .spawn()
                .unwrap();
            Some(sub)
        } else {
            assert!(this.ends_with("SampleHelper406.exe"));
            None
        };
        if child.is_none() {
            std::fs::write(dir.join("ready.qa"), b"1").unwrap()
        }
        for _ in 0..340 {
            if dir.join("end.qa").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if let Some(ref mut c) = child {
            let _ = c.wait();
        }
    }
    #[test]
    #[ignore = "Checks process identity on a dedicated child of the VM test runner only"]
    fn vm_pinned_child() {
        let dir = scratch().join("ReviewExamples");
        std::fs::create_dir(&dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(exe, scratch().join("tests.exe"));
        let helper = dir.join("SampleHelper406.exe");
        std::fs::copy(exe, &helper).unwrap();
        let mut proc = std::process::Command::new(&helper)
            .args([
                "--ignored",
                "--exact",
                "processes::review::tests::vm_sleeper",
            ])
            .spawn()
            .unwrap();
        for _ in 0..60 {
            if dir.join("ready.qa").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100))
        }
        assert!(dir.join("ready.qa").exists());
        let plan = Plan {
            applications: vec!["SampleHelper406.exe".into()],
            ..only()
        };
        let rows = read(&plan).unwrap();
        assert_eq!(rows.len(), 1);
        let mut row = rows[0].clone();
        assert_eq!(row.id.pid, proc.id());
        assert_eq!(std::path::PathBuf::from(&row.id.path), helper);
        row.id.born += 1;
        assert!(!close_one(&row));
        assert!(proc.try_wait().unwrap().is_none());
        row.id = rows[0].id.clone();
        row.id.path.push('x');
        assert!(!close_one(&row));
        assert!(proc.try_wait().unwrap().is_none());
        assert!(close_one(&rows[0]));
        assert_eq!(proc.wait().unwrap().code(), Some(1));
        assert!(read(&plan).unwrap().is_empty());
        println!(
            "Pinned scratch child only: rejected birth/path mismatch, confirmed exit, empty refreshed list"
        );
    }
}
