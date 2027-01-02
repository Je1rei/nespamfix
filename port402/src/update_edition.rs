//! Public releases use the same immutable clients and persistent profile as
//! the original migration. Only Rust downloads, validates and commits updates.
use super::*;
use serde_json::{Value,json};
use std::io::Write;

fn id() -> Res<String> {
    let mut b=[0u8;16];
    if !crate::servers::http::random(&mut b) {return Err(IO.into())}
    Ok(b.iter().map(|x|format!("{x:02x}")).collect())
}
fn tree(dir:&Path) -> Res<(String, Vec<fs::File>)> {
    let mut todo=vec![dir.to_owned()];
    let mut files=Vec::new();
    while let Some(d)=todo.pop() {
        assets::ordinary(&d,true)?;
        for entry in fs::read_dir(d).map_err(|_|IO)? {
            let path=entry.map_err(|_|IO)?.path();
            if path.is_dir() {
                assets::ordinary(&path,true)?;
                todo.push(path);
            } else {
                let name=path.strip_prefix(dir).map_err(|_|BAD)?.to_str().ok_or(BAD)?.to_owned();
                files.push((name,path));
            }
            if files.len()+todo.len()>4096 {return Err(BAD.into())}
        }
    }
    // EditionPackage.Fingerprint uses StringComparer.Ordinal and Windows separators.
    files.sort_by(|a,b|a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let mut hash=Sha256::new();
    let mut locks=vec![];
    for (name,path) in files {
        let mut f=handoff::keep(&path)?;
        let mut content=Sha256::new();
        let mut buffer=[0;65536];
        loop {
            let n=f.read(&mut buffer).map_err(|_|IO)?;
            if n==0{break}
            content.update(&buffer[..n]);
        }
        hash.update(name.as_bytes()); hash.update([0]); hash.update(content.finalize());
        locks.push(f);
    }
    Ok((hash.finalize().iter().map(|b|format!("{b:02X}")).collect(),locks))
}
fn owner() -> Res<&'static Path> {
    let root=crate::classic::root().ok_or(BAD)?;
    let parent=root.parent().and_then(Path::parent).ok_or(BAD)?;
    assets::ordinary(parent,true)?;
    Ok(parent)
}
fn unpack_public(dir:&Path,tag:&str,data:&[u8],stop:&AtomicBool)->Res<()> {
    let prefix=format!("Nespamfix-{}-win-x64/",tag.strip_prefix('v').ok_or(BAD)?);
    unpack(data,1024*1024*1024,|name,bytes|{
        if stop.load(Ordering::Acquire){return Err(CANCEL.into())}
        let relative=name.strip_prefix(&prefix).ok_or(BAD)?;
        let target=dir.join(relative);
        let parent=target.parent().ok_or(BAD)?;
        if !parent.starts_with(dir) {return Err(BAD.into())}
        fs::create_dir_all(parent).map_err(|_|IO)?;
        for d in parent.ancestors().take_while(|d|*d!=dir) {assets::ordinary(d,true)?}
        let mut f=fs::File::create_new(target).map_err(|_|IO)?;
        f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|_|IO.into())
    })?;
    let doc:Value=serde_json::from_slice(&fs::read(dir.join("classic-bridge-v1.json")).map_err(|_|BAD)?).map_err(|_|BAD)?;
    if doc["protocol"]!=1 || doc["returnToClassic"]!=true || doc["tag"]!=tag {return Err(BAD.into())}
    assets::ordinary(&dir.join("NespamfixRust.exe"),false)
}
pub(super) fn stage(r:&Release,data:&[u8],stop:&AtomicBool)->Res<Candidate>{
    if r.tag!=format!("v{}rust",r.version) || r.name!=format!("Nespamfix-{}rust-win-x64.zip",r.version)
        || data.len() as u64!=r.size || sha(data)!=r.digest || !newer(&r.version,VERSION) {return Err(BAD.into())}
    let slot=owner()?.join(id()?);
    fs::create_dir(&slot).map_err(|_|IO)?;
    let mut temp=Stage(Some(slot));
    let dir=temp.path().join("client");
    fs::create_dir(&dir).map_err(|_|IO)?;
    unpack_public(&dir,&r.tag,data,stop)?;
    let exe=dir.join("NespamfixRust.exe");
    if Some(binary_version(&exe)?)!=numbers(&r.version) {return Err(BAD.into())}
    let (manifest,_)=tree(&dir)?;
    temp.commit();
    Ok(Candidate{dir,digest:r.digest.clone(),manifest,version:r.version.clone()})
}

#[cfg(not(test))]
pub struct Switch {
    pub(crate) resume:services::Resume,
    old:Vec<u8>, next:Value, client:PathBuf, marker:PathBuf,
    _locks:Vec<fs::File>,
}
#[cfg(not(test))]
pub(super) fn prepare(c:&Candidate,stop:&AtomicBool)->Res<Switch>{
    let owner=owner()?;
    let slot=c.dir.parent().ok_or(BAD)?;
    let cid=slot.file_name().and_then(|s|s.to_str()).ok_or(BAD)?;
    if cid.len()!=32 || !cid.bytes().all(|b|b.is_ascii_hexdigit()) || slot.parent()!=Some(owner)
        || c.dir!=slot.join("client") || !newer(&c.version,VERSION){return Err(BAD.into())}
    assets::ordinary(slot,true)?;
    let marker=owner.join("active.json");
    assets::ordinary(&marker,false)?;
    let old=fs::read(&marker).map_err(|_|IO)?;
    let mut next:Value=serde_json::from_slice(&old).map_err(|_|BAD)?;
    let profile=crate::classic::root().ok_or(BAD)?.parent().ok_or(BAD)?;
    let current=next["ClientId"].as_str().or_else(||next["Id"].as_str()).ok_or(BAD)?;
    if current.len()!=32 || !current.bytes().all(|b|b.is_ascii_hexdigit()) ||
        profile.file_name().and_then(|s|s.to_str())!=next["Id"].as_str() ||
        assets::base()?!=owner.join(current).join("client") || current==cid ||
        next["Version"]!=format!("{VERSION}rust"){return Err(BAD.into())}
    let (hash,locks)=tree(&c.dir)?;
    if hash!=c.manifest {return Err(BAD.into())}
    if stop.load(Ordering::Acquire) {return Err(CANCEL.into())}
    next["ClientId"]=json!(cid);
    next["Version"]=json!(format!("{}rust",c.version));
    next["TreeHash"]=json!(hash);
    let switch=Switch{resume:Default::default(),old,next,client:c.dir.clone(),marker,_locks:locks};
    switch.check()?;
    Ok(switch)
}
#[cfg(not(test))]
impl Switch {
    pub(super) fn check(&self)->Res<()>{
        assets::ordinary(&self.marker,false)?;
        if fs::read(&self.marker).map_err(|_|IO)?!=self.old || crate::tunnel::armed()? {
            return Err("Профиль изменился или включена защита VPN".into())
        }
        Ok(())
    }
    pub(super) fn activate(mut self) {
        if self.launch(false).is_err() {
            // If activation failed before the atomic marker replacement, the
            // original verified slot can consume the same one-shot resume request.
            if self.resume!=Default::default() && self.recover().is_ok(){return;}
            // Normal entry through the installation's unchanged shortcut. It
            // reads the original verified marker, never starts an update UI.
            if let Ok(host)=crate::classic::launcher() {
                let _=std::process::Command::new(host).current_dir(host.parent().unwrap()).spawn();
            }
        }
    }
    fn recover(&mut self)->Res<()>{
        self.check()?;
        self.next=serde_json::from_slice(&self.old).map_err(|_|BAD)?;
        let current=self.next["ClientId"].as_str().or_else(||self.next["Id"].as_str()).ok_or(BAD)?.to_owned();
        self.client=assets::base()?;
        if self.client!=owner()?.join(&current).join("client"){return Err(BAD.into())}
        self.next["ClientId"]=json!(current);
        self.launch(true)
    }
    fn launch(&self,recovery:bool)->Res<()>{
        use std::{io::BufRead,process::{Command,Stdio}};
        self.check()?;
        let nonce=id()?;
        let host=crate::classic::launcher()?;
        let dir=crate::classic::root().and_then(Path::parent).ok_or(BAD)?;
        let request=dir.join(format!("request-{nonce}.json"));
        let pid=std::process::id();
        let ticket=json!({"Host":host,"Pid":pid,"Nonce":nonce,"Command":"update",
            "Id":self.next["Id"],"ClientId":self.next["ClientId"],"Version":self.next["Version"]});
        let mut file=fs::File::create_new(&request).map_err(|_|IO)?;
        let result=(||->Res<()>{
            file.write_all(ticket.to_string().as_bytes()).and_then(|_|file.sync_all()).map_err(|_|IO)?;
            drop(file);
            let mut child=Command::new(self.client.join("NespamfixRust.exe")).current_dir(&self.client)
                .arg("--classic-update-v1").arg(host).arg(dir).arg(self.next["Id"].as_str().ok_or(BAD)?)
                .arg(&nonce).arg(pid.to_string()).arg("--from-rust")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_|IO)?;
            let stdout=child.stdout.take().ok_or(IO)?;
            let (tx,rx)=std::sync::mpsc::channel();
            thread::spawn(move || {
                for line in std::io::BufReader::new(stdout.take(1024)).lines().take(2) {
                    if tx.send(line.unwrap_or_default()).is_err(){break}
                }
            });
            let expect=|s:String|->Res<()>{
                if rx.recv_timeout(Duration::from_secs(60)).ok()==Some(s){Ok(())}else{Err(BAD.into())}
            };
            let commit=(||->Res<()>{
                expect(format!("READY {nonce} -"))?;
                self.check()?;
                if !recovery && tree(&self.client)?.0!=self.next["TreeHash"].as_str().ok_or(BAD)? {return Err(BAD.into())}
                writeln!(child.stdin.as_mut().ok_or(IO)?,"{}",self.resume.command(&nonce)).map_err(|_|IO)?;
                expect(format!("ACCEPTED {nonce}"))?;
                self.check()?;
                if child.try_wait().map_err(|_|IO)?.is_some(){return Err(BAD.into())}
                if recovery {Ok(())} else {store::save(&self.marker,self.next.to_string().as_bytes())}
            })();
            if commit.is_err() {
                // Only the child created above can be awaiting this parent.
                drop(child.stdin.take());
                if child.try_wait().ok()==Some(None){let _=child.kill();let _=child.wait();}
            }
            commit
        })();
        let _=fs::remove_file(request);
        result
    }
}
