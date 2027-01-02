//! Only the local, owned TgWsProxy media sockets are eligible. Never
//! attribute unrelated NIC traffic or a complete process I/O total to a file.
use crate::{assets, connections};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    time::Instant,
};
use windows_sys::Win32::{NetworkManagement::IpHelper::*, Networking::WinSock::AF_INET};
type Res<T> = Result<T, String>;
const MIB: u64 = 1 << 20;
const WARM: u64 = 2 * MIB;
const TARGET: u64 = 32 * MIB;
const READ_ERROR: &str = "Не удалось прочитать счётчики медиасоединения";
const RESET: &str = "Соединение изменилось. Повторите замер.";
const WAIT: &str = "Загрузка не началась. Проверьте подключение прокси в Telegram.";
fn media_ports(text: &str) -> BTreeMap<u16, u16> {
    let mut ports = BTreeMap::new();
    for line in text.lines() {
        let Some((_, rest)) = line.split_once("[127.0.0.1:") else {
            continue;
        };
        let Some((port, tail)) = rest.split_once(']') else {
            continue;
        };
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        let rest = tail.trim_start();
        let rest = rest.strip_prefix("ROUTE ").unwrap_or(rest);
        let Some(rest) = rest.strip_prefix("DC") else {
            continue;
        };
        let dc = rest
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|s| s.parse::<u16>().ok());
        if rest.contains("session closed") || rest.contains("->") && !rest.contains(" media ->") {
            ports.remove(&port);
        } else if rest.contains(" media ->")
            && let Some(n @ 1..=999) = dc
        {
            ports.insert(port, n);
        }
    }
    ports
}
fn recent() -> Res<BTreeMap<u16, u16>> {
    let mut path = crate::updates::runtime::active()?;
    for sub in ["Components", "TgWsProxy", "TgWsProxy_data"] {
        path.push(sub);
        assets::ordinary(&path, true)?;
    }
    path.push("proxy.log");
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    assets::ordinary(&path, false)?;
    let mut file = File::open(path).map_err(|_| READ_ERROR)?;
    let end = file.metadata().map_err(|_| READ_ERROR)?.len();
    let start = end.saturating_sub(512 * 1024);
    file.seek(SeekFrom::Start(start)).map_err(|_| READ_ERROR)?;
    let mut bytes = Vec::new();
    file.take(end - start)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_ERROR)?;
    Ok(media_ports(&String::from_utf8_lossy(&bytes)))
}
fn bytes_sent(port: u16, client: u16) -> Res<Option<u64>> {
    // TgWsProxy binds specifically to IPv4 loopback. The PID, listening
    // port, established state and media port have all been matched first.
    let local = u32::from_ne_bytes([127, 0, 0, 1]);
    let row = MIB_TCPROW_LH {
        Anonymous: MIB_TCPROW_LH_0 {
            State: MIB_TCP_STATE_ESTAB,
        },
        dwLocalAddr: local,
        dwRemoteAddr: local,
        dwLocalPort: port.to_be().into(),
        dwRemotePort: client.to_be().into(),
    };
    let mut flag = TCP_ESTATS_DATA_RW_v0::default();
    let mut data = TCP_ESTATS_DATA_ROD_v0::default();
    // SAFETY: the two version-0 structs are separately owned for the call.
    // The unused read-only static block has a null pointer and length zero.
    let rc = unsafe {
        GetPerTcpConnectionEStats(
            &row,
            TcpConnectionEstatsData,
            (&raw mut flag).cast(),
            0,
            size_of_val(&flag) as u32,
            std::ptr::null_mut(),
            0,
            0,
            (&raw mut data).cast(),
            0,
            size_of_val(&data) as u32,
        )
    };
    if rc != 0 {
        return Err(READ_ERROR.into());
    }
    if flag.EnableCollection {
        return Ok(Some(data.DataBytesOut));
    }
    flag.EnableCollection = true;
    // SAFETY: enable only the Data counter for this one owned TCP socket.
    // No firewall or system-wide collection setting is changed.
    let rc = unsafe {
        SetPerTcpConnectionEStats(
            &row,
            TcpConnectionEstatsData,
            (&raw const flag).cast(),
            0,
            size_of_val(&flag) as u32,
            0,
        )
    };
    if rc != 0 {
        return Err("Windows не разрешила замер этого соединения".into());
    }
    Ok(None)
}
#[derive(Default)]
struct Counter {
    totals: BTreeMap<u16, u64>,
    previous: f64,
    started: Option<f64>,
    last: f64,
    dc: u16,
    intervals: usize,
}
pub enum Progress {
    Waiting,
    Running(u16, f64),
    Done(u16, f64),
}
impl Counter {
    fn advance(&mut self, now: f64, delta: BTreeMap<u16, u64>) -> Res<Progress> {
        if !now.is_finite() || now < self.previous {
            return Err(RESET.into());
        }
        match self.started {
            None if now > 45. => return Err(WAIT.into()),
            Some(start) if now - self.last > 12. || now - start > 120. => {
                return Err("Загрузка прервалась до 32 МБ. Повторите замер.".into());
            }
            _ => {}
        }
        let mut finish = None;
        for (dc, added) in delta {
            if added == 0 {
                continue;
            }
            let entry = self.totals.entry(dc).or_default();
            let before = *entry;
            *entry = before.saturating_add(added);
            if *entry < WARM {
                continue;
            }
            if self.dc != 0 && self.dc != dc {
                return Err(
                    "Загружаются файлы из разных дата-центров. Оставьте одну загрузку.".into(),
                );
            }
            let crossing = |n: u64| {
                self.previous
                    + (now - self.previous) * n.saturating_sub(before) as f64 / added as f64
            };
            self.started.get_or_insert_with(|| crossing(WARM));
            self.last = now;
            self.dc = dc;
            self.intervals += 1;
            if *entry >= WARM + TARGET {
                finish = Some(crossing(WARM + TARGET));
            }
        }
        self.previous = now;
        if let Some(start) = self.started {
            if let Some(end) = finish {
                if end - start < 0.2 || self.intervals < 2 {
                    return Err("Недостаточно данных. Повторите замер.".into());
                }
                return Ok(Progress::Done(self.dc, 32. / (end - start)));
            }
            return Ok(Progress::Running(
                self.dc,
                (self.totals[&self.dc] - WARM) as f64 / MIB as f64,
            ));
        }
        Ok(Progress::Waiting)
    }
}
pub struct Meter {
    pid: u32,
    port: u16,
    begin: Instant,
    seen: BTreeMap<(u16, u16), u64>,
    counter: Counter,
}
impl Meter {
    pub fn new(pid: u32, port: u16) -> Self {
        Self {
            pid,
            port,
            begin: Instant::now(),
            seen: BTreeMap::new(),
            counter: Counter::default(),
        }
    }
    pub fn advance(&mut self) -> Res<Progress> {
        let ports = recent()?;
        let mut sockets = Vec::new();
        if !ports.is_empty()
            && !connections::table(AF_INET, false, |pid, local, peer| {
                if pid == self.pid
                    && local == self.port
                    && let Some((client, true)) = peer
                    && let Some(dc) = ports.get(&client)
                {
                    sockets.push((client, *dc))
                }
            })
        {
            return Err(READ_ERROR.into());
        }
        let mut delta = BTreeMap::<u16, u64>::new();
        let mut seen = BTreeMap::new();
        for (client, dc) in sockets {
            if let Some(total) = bytes_sent(self.port, client)? {
                let key = (client, dc);
                if let Some(old) = self.seen.get(&key) {
                    *delta.entry(dc).or_default() += total.checked_sub(*old).ok_or(RESET)?;
                }
                seen.insert(key, total);
            }
        }
        self.seen = seen;
        self.counter
            .advance(self.begin.elapsed().as_secs_f64(), delta)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_open_media_ports_are_counted() {
        let log = "[127.0.0.1:8010] ROUTE DC2m media -> a\n[127.0.0.1:1800] DC3 media -> b\n[127.0.0.1:8010] DC2m session closed\n[127.0.0.1:8110] DC4 -> other\n[127.0.0.1:7212] DC2 media -> c\n[127.0.0.1:7212] DC2 -> other";
        assert_eq!(media_ports(log), BTreeMap::from([(1800, 3)]));
    }
    #[test]
    fn interpolates_warmup_and_target() {
        let mut c = Counter::default();
        for t in 1..5 {
            let _ = c.advance(t as f64, BTreeMap::from([(2, 8 * MIB)])).unwrap();
        }
        assert!(
            matches!(c.advance(5.,BTreeMap::from([(2,8*MIB)])).unwrap(),Progress::Done(2,v) if (v-8.).abs()<0.001)
        );
        let mut c = Counter::default();
        assert!(c.advance(46., BTreeMap::new()).is_err());
        assert!(
            c.advance(1., BTreeMap::from([(2, 8 * MIB), (4, 5 * MIB)]))
                .is_err()
        );
    }
}
