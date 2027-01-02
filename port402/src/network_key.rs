//! Fingerprints for remembered, network-specific UI selections.
//! Read connected network IDs on a worker and never store a name or raw GUID.
//! An adapter index, SSID, gateway or private address alone is not an identity.
use sha2::{Digest, Sha256};
use windows::Win32::{
    Networking::NetworkListManager::{
        INetworkListManager, NLM_ENUM_NETWORK_CONNECTED, NetworkListManager,
    },
    System::Com::{
        CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
        CoInitializeEx, CoUninitialize,
    },
};

const MAX_NETWORKS: usize = 64;
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard exists only after a successful CoInitializeEx.
        unsafe { CoUninitialize() }
    }
}

fn key(mut ids: Vec<u128>) -> Option<String> {
    if ids.is_empty() || ids.len() > MAX_NETWORKS || ids.contains(&0) {
        return None;
    }
    ids.sort_unstable();
    ids.dedup();
    let mut hash = Sha256::new();
    hash.update(b"nf-network-nlm-v3\0");
    for id in ids {
        hash.update(id.to_be_bytes())
    }
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn connected() -> Option<String> {
    // SAFETY: COM and all interfaces live on this synchronous worker. Fetch
    // exactly one initialized object per call, release it before the next,
    // and finish the apartment after the enumerator and manager drop.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let manager: INetworkListManager = CoCreateInstance(
            &NetworkListManager,
            None,
            CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
        )
        .ok()?;
        let networks = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED).ok()?;
        let mut ids = Vec::new();
        loop {
            let mut item = [None];
            let mut fetched = 0;
            networks.Next(&mut item, Some(&mut fetched)).ok()?;
            match (fetched, item[0].take()) {
                (0, None) => return key(ids),
                (1, Some(n)) if ids.len() < MAX_NETWORKS => {
                    ids.push(n.GetNetworkId().ok()?.to_u128())
                }
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_nonempty_set_of_connected_network_ids_is_reusable() {
        assert_eq!(key(vec![]), None);
        assert_eq!(key(vec![0, 11]), None);
        assert_eq!(key(vec![1; 65]), None);
        let a = key(vec![12, 11, 11]).unwrap();
        assert_eq!(key(vec![11, 12]).as_deref(), Some(a.as_str()));
        assert_ne!(key(vec![11, 13]), Some(a.clone()));
        assert_ne!(key(vec![11]), Some(a.clone()));
        assert_eq!(a.len(), 64);
    }
}
