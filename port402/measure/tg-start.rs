//! Bound the startup observation independently of the shipping timeout.
//! Run only from the isolated Windows fixture and only against its bundled proxy.
use super::*;

fn report_io(session: &Session, attempt: u32, elapsed: Duration, active: u32) {
    let mut io = IO_COUNTERS::default();
    // SAFETY: the session owns the launcher handle and the output is valid.
    if unsafe { GetProcessIoCounters(session.process.as_raw_handle(), &mut io) } != 0 {
        println!(
            "IO attempt={attempt} ms={} active={active} read={} written={} writes={}",
            elapsed.as_millis(),
            io.ReadTransferCount,
            io.WriteTransferCount,
            io.WriteOperationCount,
        );
    }
}

#[test]
#[ignore = "Диагностика запуска штатной копии в отдельной тестовой Windows"]
fn vm_startup_timing() {
    assert!(crate::updates::isolated_guest());
    let root = crate::assets::base().unwrap();
    let name = root.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("Rust406UpdatesEngineTgTiming"));
    assert!(!crate::diagnostics::status().2);
    let components = crate::updates::runtime::components().unwrap();
    assert!(components.starts_with(&root));
    let dir = components.join("TgWsProxy");
    let exe = dir.join("TgWsProxy.exe");
    assert!(regular(&components) && regular(&dir) && regular(&exe));
    crate::assets::verify_telegram().unwrap();
    let bind = std::net::Ipv4Addr::LOCALHOST;
    let port = std::net::TcpListener::bind((bind, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut slow = 0;
    for attempt in 1..=9 {
        assert!(!crate::diagnostics::status().2);
        assert_eq!(
            prepare_bound(&dir, false, port, false, Some(false), Some(0), bind).unwrap(),
            port
        );
        let mut session = Session::launch(&dir, &exe).unwrap();
        let start = Instant::now();
        let mut worker = None;
        let mut next_record = Duration::ZERO;
        let mut previous = 0;
        loop {
            let elapsed = start.elapsed();
            if !session.alive() {
                let mut code = 0;
                // SAFETY: the handle remains owned, including after process exit.
                let ok = unsafe { GetExitCodeProcess(session.process.as_raw_handle(), &mut code) };
                panic!(
                    "launcher exited attempt={attempt} elapsed={elapsed:?} code={code} read={ok}"
                );
            }
            let active = session.job.active_processes().unwrap();
            if active > 1 {
                worker.get_or_insert(elapsed);
            }
            if active != previous || elapsed >= next_record {
                report_io(&session, attempt, elapsed, active);
                previous = active;
                next_record = elapsed + Duration::from_secs(1);
            }
            if session.listening(port, bind) {
                break;
            }
            let remaining = Duration::from_secs(25).saturating_sub(start.elapsed());
            assert!(!remaining.is_zero(), "no owned socket after 25 seconds");
            thread::sleep(remaining.min(Duration::from_millis(100)));
        }
        let ready = start.elapsed();
        let worker = worker.unwrap_or(ready);
        assert!(session.listener.is_some());
        println!(
            "READY attempt={attempt} worker_ms={} owned_ms={}",
            worker.as_millis(),
            ready.as_millis()
        );
        slow += u32::from(worker >= Duration::from_secs(10));
        let mut proxy = Proxy(Some(session), None);
        assert!(proxy.pid().is_some() && proxy.running());
        let client = std::net::TcpStream::connect((bind, port)).unwrap();
        drop(client);
        proxy.stop_for_restart().unwrap();
        assert!(std::net::TcpListener::bind((bind, port)).is_ok());
        if attempt >= 6 && slow > 0 {
            break;
        }
    }
    // Exercise the shipping wait with a controlled start offset. The real
    // launcher must already have written data and still be the only member
    // when the synthetic clock reaches 10s. No real process is suspended.
    assert!(!crate::diagnostics::status().2);
    let mut session = Session::launch(&dir, &exe).unwrap();
    let begin = Instant::now();
    loop {
        assert!(session.alive() && begin.elapsed() < Duration::from_secs(10));
        if session.wrote_data() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(session.job.active_processes().unwrap(), 1);
    let shifted = Instant::now() - Duration::from_secs(10);
    session.wait_for_listener(port, bind, shifted).unwrap();
    let elapsed = shifted.elapsed().as_millis();
    assert!(session.listener.is_some());
    let mut proxy = Proxy(Some(session), None);
    assert!(proxy.pid().is_some() && proxy.running());
    proxy.stop_for_restart().unwrap();
    assert!(std::net::TcpListener::bind((bind, port)).is_ok());
    println!("GRACE simulated_ms=10000 owned_ms={elapsed} stopped=true");
    println!("Finished local startup timing slow={slow}");
}
