// Compiled into the guest-only test executable. No test may reuse a browser
// profile or control the resident Discord process. Return counts, never IPs.
fn actual_apps(phase: &str) {
    if std::env::var("RUST404_APP_CHECK").as_deref() != Ok("lab-only") {
        return;
    }
    guest();
    let script = r#"
$ErrorActionPreference='Stop'
if($env:COMPUTERNAME -ne 'DESKTOP-BEKIN16'){throw 'Wrong guest'}
$ids=@(Get-Process Discord -ErrorAction SilentlyContinue|ForEach-Object {$_.Id})
$addresses=@(Get-NetIPAddress -InterfaceIndex 8|ForEach-Object {$_.IPAddress})
$connections=@(Get-NetTCPConnection -State Established|Where-Object {$_.OwningProcess -in $ids -and $_.RemoteAddress -notin '127.0.0.1','::1' -and !$_.RemoteAddress.StartsWith('127.')})
$outside=@($connections|Where-Object {$_.LocalAddress -notin $addresses})
"Discord established TCP=$($connections.Count) outside physical adapter=$($outside.Count)"
if(!$connections.Count -or $outside.Count){throw 'Discord route not confirmed'}
$chrome=Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'
if(!(Test-Path -LiteralPath $chrome)){throw 'Chrome missing'}
$browserProfile=$env:RUST404_BROWSER_DIR
$direct=& "$env:SystemRoot\System32\curl.exe" -q --noproxy '*' -4 --fail --silent --max-time 8 'https://api.ipify.org/'
if($LASTEXITCODE -or $direct -notmatch '^\d{1,3}(\.\d{1,3}){3}$'){throw 'IPv4 control unavailable'}
$start=New-Object Diagnostics.ProcessStartInfo
$start.FileName=$chrome
$start.Arguments='--headless --disable-background-networking --disable-default-apps --disable-extensions --disable-sync --no-first-run --no-default-browser-check --user-data-dir="'+$browserProfile+'" --dump-dom https://api.ipify.org/'
$start.UseShellExecute=$false
$start.RedirectStandardOutput=$true
$start.RedirectStandardError=$true
$start.CreateNoWindow=$true
$p=[Diagnostics.Process]::Start($start)
$out=$p.StandardOutput.ReadToEndAsync()
$err=$p.StandardError.ReadToEndAsync()
if(!$p.WaitForExit(17000)){$p.Kill();throw 'Chrome timeout'}
if(!$out.Wait(2500) -or $p.ExitCode -or $out.Result -notmatch ('>\s*'+[regex]::Escape($direct)+'\s*<')){throw 'Chrome could not confirm the same direct IPv4'}
'Chrome IPv4 matches direct control'
"#;
    let ps = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let temp = std::env::temp_dir();
    let browser = temp.join(format!(
        "nespamfix404-browser-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&browser).unwrap();
    let r = Command::new(ps)
        .env("RUST404_BROWSER_DIR", &browser)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    if browser.parent() == Some(temp.as_path()) && crate::assets::ordinary(&browser, true).is_ok() {
        for _ in 0..5 {
            if std::fs::remove_dir_all(&browser).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(250))
        }
    }
    println!("{phase}: {}", String::from_utf8_lossy(&r.stdout));
    assert!(
        r.status.success(),
        "{phase} {}",
        String::from_utf8_lossy(&r.stderr)
    );
}
#[test]
#[ignore = "guest child process with established TCP and UDP sockets"]
fn held_sockets() {
    guest();
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let peer = SocketAddr::from(([162, 159, 207, 0], 3478));
    socket
        .set_read_timeout(Some(Duration::from_millis(1300)))
        .unwrap();
    let exchange = |attempt: u32| {
        let mut data = [0u8; 20];
        data[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        data[8..12].copy_from_slice(&std::process::id().to_be_bytes());
        data[12..16].copy_from_slice(&attempt.to_be_bytes());
        data[16..].copy_from_slice(&0x4040404u32.to_be_bytes());
        let mut buf = [0; 512];
        socket.send_to(&data, peer).is_ok()
            && socket.recv_from(&mut buf).is_ok_and(|(n, from)| {
                n >= 20 && from == peer && buf[..2] == [1, 1] && buf[4..20] == data[4..20]
            })
    };
    assert!(exchange(1) || exchange(2), "UDP control unavailable");
    let mut tcp =
        TcpStream::connect_timeout(&([1, 1, 1, 1], 80).into(), Duration::from_secs(3)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
    println!("PRECONNECTED");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "go");
    let mut head = [0; 5];
    let direct = tcp
        .write_all(b"HEAD / HTTP/1.1\r\nHost: 1.1.1.1\r\nConnection: close\r\n\r\n")
        .is_ok()
        && tcp.read_exact(&mut head).is_ok()
        && &head == b"HTTP/";
    let stun = exchange(3) || exchange(4);
    println!("AFTER tcp={direct} udp={stun}");
}
fn connected_probe(exe: &str) -> (Child, BufReader<std::process::ChildStdout>) {
    let mut process = Command::new(app().unwrap().with_file_name(exe))
        .args([
            "--ignored",
            "--exact",
            "tunnel::tests::held_sockets",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(process.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "could not establish control sockets for {exe}"
        );
        if line.contains("PRECONNECTED") {
            break;
        }
    }
    (process, reader)
}
#[test]
#[ignore = "guest only: existing flows on both sides of WFP transaction"]
fn vm_established() {
    let _cleanup = preflight();
    let mut control = connected_probe(OTHER);
    let mut selected = connected_probe(SELECTED);
    change_guard("arm", Some(&plan(Mode::OnlySelected, true))).unwrap();
    for proc in [&mut control, &mut selected] {
        proc.0.stdin.take().unwrap().write_all(b"go\n").unwrap();
    }
    for (exe, (mut proc, mut reader), direct) in
        [(OTHER, control, true), (SELECTED, selected, false)]
    {
        let mut data = String::new();
        reader.read_to_string(&mut data).unwrap();
        println!("{exe} existing sockets {data}");
        assert!(
            proc.wait().unwrap().success()
                && data.contains(&format!("AFTER tcp={direct} udp={direct}"))
        );
    }
    release().unwrap();
}
