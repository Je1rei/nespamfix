//! Measurements made while (and only while) the candidate is running.
//! Data layout matches the ZapretConfig cache consumed by the WPF picker.
use crate::{diagnostics, servers, zapret::Choice};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
pub struct Measurement {
    pub data: Value,
    pub passed: usize,
    pub count: usize,
}
pub fn measure(choice: &Choice, stop: &AtomicBool) -> Option<Measurement> {
    let mut tests = serde_json::Map::new();
    let mut times = vec![];
    let mut passed = 0;
    let services = [
        ("Telegram Web", "web.telegram.org", "/"),
        ("Discord", "discord.com", "/app"),
        ("DiscordStatus", "discordstatus.com", "/api/v2/status.json"),
        ("DiscordGateway", "discord.com", "/api/v10/gateway"),
        ("YouTube", "www.youtube.com", "/generate_204"),
        (
            "YouTubeImages",
            "i.ytimg.com",
            "/vi/jNQXAC9IVRw/mqdefault.jpg",
        ),
        ("Google", "www.google.com", "/"),
    ];
    let samples = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for (name, host, path) in services {
            let results = &samples;
            let _ = std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut details = [None, None];
                for (i, tls13) in [false, true].into_iter().enumerate() {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let before = std::time::Instant::now();
                    if diagnostics::protocol(host, path, tls13)
                        .is_some_and(|code| (200..400).contains(&code))
                    {
                        details[i] = Some(before.elapsed().as_millis().max(1) as u64)
                    }
                }
                results.lock().unwrap().push((name, details));
            });
        }
    });
    let records = samples.into_inner().ok()?;
    if records.len() != services.len() || stop.load(Ordering::Acquire) {
        return None;
    }
    for (name, details) in records {
        let status = |ok| if ok { "OK" } else { "ERROR" };
        let time = details.into_iter().flatten().min();
        if let Some(ms) = time {
            passed += 1;
            times.push(ms);
        }
        tests.insert(name.to_owned(),json!({"ServiceName":name,"HttpStatus":status(time.is_some()),"Tls12Status":status(details[0].is_some()),"Tls13Status":status(details[1].is_some()),"Ping":time.unwrap_or(0)}));
    }
    let list = servers::catalog()
        .iter()
        .filter(|v| v.steam(choice.steam))
        .collect::<Vec<_>>();
    let measured = Mutex::new(Vec::new());
    servers::run(&list, None, stop, false, |r| {
        measured.lock().unwrap().push(r)
    });
    let measured = measured.into_inner().ok()?;
    if measured.len() != list.len() || stop.load(Ordering::Acquire) {
        return None;
    }
    for r in measured {
        let t = r.target()?;
        if r.ok {
            passed += 1
        }
        tests.insert(format!("Steam{}",t.key),json!({"ServiceName":format!("Steam · {}",t.title),"TransferOk":r.ok,"TransferDetails":r.detail,"Ping":r.ms}));
    }
    let count = tests.len();
    let ping = if times.is_empty() {
        0
    } else {
        times.iter().sum::<u64>() / times.len() as u64
    };
    let data = json!({"Name":format!("{}.bat",choice.name),"Tests":tests,"SuccessCount":passed,"ErrorCount":count-passed,"AveragePing":ping,"IsValid":count==passed,
 "SteamRulesTested":(["Off","Media","Cloud","All"][choice.steam as usize])});
    Some(Measurement {
        data,
        passed,
        count,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only HTTP/TLS client comparison in the Windows lab"]
    fn vm_protocols() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let c = Choice::from(&json!({"zapretGeneration":2,"steam":2}));
        let result = measure(&c, &AtomicBool::new(false)).unwrap();
        assert_eq!(result.count, 12);
        assert!(result.passed > 0);
        assert!(result.data["Tests"]["SteamCloudS3"]["TransferOk"].is_boolean());
        println!(
            "{} of {} HTTPS and Steam replies, response time {} ms",
            result.passed, result.count, result.data["AveragePing"]
        );
        let mut settings = json!({});
        crate::profile::transfer::strategies::results::save(&mut settings, true, &[result.data])
            .unwrap();
        assert!(
            crate::profile::transfer::strategies::results::display(&settings, true, "general", 0)
                .is_some()
        );
    }
}
