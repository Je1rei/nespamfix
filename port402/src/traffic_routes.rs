//! Ephemeral Xray decisions. Never persist raw access lines, domains or PIDs.
use super::*;
use std::net::SocketAddr;
use crate::selection::{Mode,Plan};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Decision {
    source:SocketAddr, destination:SocketAddr, class:usize, local:bool,
}
fn address(s:&str)->Option<SocketAddr>{
    let addr=s.strip_prefix("tcp:").unwrap_or(s).parse::<SocketAddr>().ok()?;
    Some(SocketAddr::new(addr.ip().to_canonical(),addr.port()))
}
fn decision(line:&str)->Option<Decision>{
    let (left,right)=line.split_once(" accepted tcp:")?;
    let source=address(left.split_whitespace().last()?)?;
    let (target,route)=right.split_once(" [")?;
    let destination=address(target)?;
    let mut parts=route.split_once(']')?.0.split_whitespace();
    let local=match parts.next()? {
        "windows-tun"=>false,
        "local-app-relay"|"local-probe"=>true,
        _=>return None,
    };
    if !matches!(parts.next()?, "->"|">>"|"==>"){return None}
    let class=match parts.next()? {"direct"=>0,"proxy"=>2,_=>return None};
    if parts.next().is_some() || (local && !source.ip().is_loopback()){return None}
    Some(Decision{source,destination,class,local})
}
#[derive(Default)]
struct Log {
    rows:HashMap<(SocketAddr,Option<SocketAddr>),(Decision,Instant)>,
    hints: Vec<&'static str>,
}
impl Log {
    fn insert(&mut self,d:Decision,now:Instant){
        if self.rows.len()>=4096 {
            self.rows.retain(|_,(_,t)|now.saturating_duration_since(*t)<Duration::from_secs(8));
            if self.rows.len()>=4096 { self.rows.clear(); }
        }
        self.rows.insert((d.source,(!d.local).then_some(d.destination)),(d,now));
    }
}
#[derive(Clone)]
pub(crate) struct Routes {
    pid:u32, ports:Vec<u16>, log:Arc<Mutex<Log>>,
    bypass:Option<(Mode,Vec<String>)>,
}
impl Routes {
    pub(crate) fn capture(child:&mut std::process::Child,cfg:&serde_json::Value)->Option<Self>{
        use std::io::{BufRead,BufReader};
        let ports=cfg["inbounds"].as_array()?.iter()
            .filter(|b|b["protocol"]=="socks" && b["listen"]=="127.0.0.1")
            .filter_map(|b|u16::try_from(b["port"].as_u64()?).ok()).collect();
        let log=Arc::new(Mutex::new(Log::default()));
        let writer=log.clone();
        let out=child.stdout.take()?;
        thread::Builder::new().name("map-routes".into()).spawn(move||{
            let mut reader=BufReader::new(out);
            let mut bytes=Vec::with_capacity(512);
            let mut overflow=false;
            loop {
                bytes.clear();
                let Ok(n)=reader.by_ref().take(4096).read_until(b'\n',&mut bytes) else{break};
                if n==0{break}
                if !bytes.ends_with(b"\n"){overflow=true;continue}
                if std::mem::take(&mut overflow){continue}
                let Ok(line)=std::str::from_utf8(&bytes) else { continue };
                if let Some(d)=decision(line) {
                    if let Ok(mut rows)=writer.lock() {rows.insert(d,Instant::now())}
                } else if let Some(hint)=crate::tunnel::diagnostic::core(line)
                    && let Ok(mut log)=writer.lock() && !log.hints.contains(&hint) && log.hints.len()<4 {
                    log.hints.push(hint);
                }
            }
        }).ok()?;
        Some(Self{pid:child.id(),ports,log,bypass:Some((Mode::OnlySelected,vec![]))})
    }
    pub(crate) fn take_hints(&self) -> Vec<&'static str> {
        self.log.lock().map(|mut log|std::mem::take(&mut log.hints)).unwrap_or_default()
    }
    pub(crate) fn vpn(mut self,plan:&Plan,children:&[String])->Self {
        self.bypass=plan.relay().then(||(plan.mode,plan.applications.iter().chain(children).cloned().collect()));
        self
    }
    #[cfg(test)]
    pub(crate) fn observed(&self,source:SocketAddr,dest:SocketAddr,class:usize)->bool{
        self.log.lock().unwrap().rows.values().any(|(d,_)|d.source==source && d.destination==dest && d.class==class)
    }
    fn physical_pids(&self)->HashSet<u32> {
        let Some((mode,names))=&self.bypass else{return HashSet::new()};
        let Ok(list)=crate::processes::snapshot() else{return HashSet::new()};
        let mut selected:HashSet<_>=list.iter().filter(|p|names.iter().any(|name|name.eq_ignore_ascii_case(&p.name))).map(|p|p.pid).collect();
        if *mode==Mode::OnlySelected {
            // Err towards unknown for descendants not yet added to the relay.
            loop {
                let before=selected.len();
                for p in &list {if selected.contains(&p.parent){selected.insert(p.pid);}}
                if selected.len()==before{break}
            }
        }
        list.iter().filter(|p|p.pid!=self.pid && !p.name.is_empty() && selected.contains(&p.pid)==(*mode==Mode::ExceptSelected)).map(|p|p.pid).collect()
    }
    pub(super) fn snapshot(&self)->SampleRoutes{
        let now=Instant::now();
        let rows=self.log.lock().map(|mut l|{
            l.rows.retain(|_,(_,t)| now.saturating_duration_since(*t)<=Duration::from_secs(8));
            l.rows.clone()
        }).unwrap_or_default();
        SampleRoutes{pid:self.pid,ports:self.ports.clone(),rows,bypass:self.physical_pids()}
    }
}
pub(super) struct SampleRoutes {
    pid:u32, ports:Vec<u16>, rows:HashMap<(SocketAddr,Option<SocketAddr>),(Decision,Instant)>,
    bypass:HashSet<u32>,
}
#[derive(Default)]
pub(super) struct Live {
    connections:HashMap<Flow,Decision>,
    generation:Option<Arc<Mutex<Log>>>,
}
impl Live {
    pub(super) fn begin(&mut self,src:Option<&Routes>)->Self{
        if !matches!((&self.generation,src),(Some(a),Some(b)) if Arc::ptr_eq(a,&b.log)){
            self.connections.clear();
        }
        Self{connections:HashMap::new(),generation:src.map(|s|s.log.clone())}
    }
    pub(super) fn route(&mut self,old:&Self,flow:Flow,s:&SampleRoutes,physical:&HashSet<IpAddr>)->Option<(IpAddr,usize)>{
        let peer=SocketAddr::new(flow.peer.to_canonical(),flow.remote);
        let local=SocketAddr::new(flow.local.to_canonical(),flow.port);
        let key=if flow.pid==s.pid && s.ports.contains(&flow.port) && local.ip().is_loopback() && peer.ip().is_loopback() {
            (peer,None)
        } else {(local,Some(peer))};
        if let Some(d)=s.rows.get(&key).map(|r|&r.0).or_else(||old.connections.get(&flow)) {
            self.connections.insert(flow,*d);
            return Some((d.destination.ip(),d.class))
        }
        (physical.contains(&local.ip()) && s.bypass.contains(&flow.pid)).then_some((peer.ip(),0))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_decisions_only(){
        let d=decision("2027 from tcp:127.0.0.1:1234 accepted tcp:1.2.3.4:443 [local-app-relay -> proxy]").unwrap();
        assert_eq!(d.class,2);
        assert!(decision("from 127.0.0.1:1234 accepted tcp:example.org:443 [local-app-relay -> direct]").is_none());
        assert!(decision("from 127.0.0.1:1234 accepted tcp:1.1.1.1:443 [local-app-relay -> block]").is_none());
        let d2=decision("from [::ffff:10.0.0.1]:1234 accepted tcp:1.2.3.4:443 [windows-tun >> direct]").unwrap();
        assert_eq!(d2.source,"10.0.0.1:1234".parse().unwrap());
        assert_eq!(d2.class,0);
        let mut rows=Log::default();
        for row in [d,d2]{rows.insert(row,Instant::now());}
        let s=SampleRoutes{pid:9,ports:vec![1000],rows:rows.rows,bypass:HashSet::new()};
        let old=Live::default();
        let mut live=Live::default();
        let f=Flow{pid:9,local:d.source.ip(),peer:d.source.ip(),port:1000,remote:1234};
        let ips=HashSet::new();
        assert_eq!(live.route(&old,f,&s,&ips),Some((d.destination.ip(),2)));
        for other in [Flow{pid:8,..f},Flow{port:1001,..f},Flow{remote:1235,..f}]{
            assert!(live.route(&old,other,&s,&ips).is_none());
        }
        let tun=Flow{pid:5,local:d2.source.ip(),peer:d2.destination.ip(),port:1234,remote:443};
        assert_eq!(live.route(&old,tun,&s,&ips),Some((d2.destination.ip(),0)));
        assert!(live.route(&old,Flow{remote:80,..tun},&s,&ips).is_none());
        live.begin(None);
        assert!(live.connections.is_empty());
    }
}
