//! Popup placement in monitor-local logical units. Windows supplies physical clicks.
pub fn list_height(work_height: f32) -> f32 {
    (work_height - height(true) - 8.).clamp(0., 180.).floor()
}
pub const WIDTH: f32 = 282.;
pub fn height(dns: bool) -> f32 {
    468. + if dns { 46. } else { 0. }
}
pub fn origin(cursor: i32, scale: f32, start: f32, end: f32, extent: f32) -> f32 {
    let lo = start + 4.;
    (cursor as f32 / scale - extent).clamp(lo, (end - extent - 4.).max(lo))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Targets {
    pub zap: bool,
    pub tg: Option<u32>,
}
pub fn targets(busy: bool, owned_zap: bool, owned_tg: Option<u32>) -> Option<Targets> {
    (!busy && (owned_zap || owned_tg.is_some())).then_some(Targets {
        zap: owned_zap,
        tg: owned_tg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn taskbar_and_mixed_dpi() {
        assert_eq!(origin(1900, 1.25, 0., 1536., WIDTH), 1238.);
        assert_eq!(origin(-20, 1.5, -1280., 0., WIDTH).round(), -295.);
        assert_eq!(origin(1080, 1., 0., 1040., height(true)), 522.);
        assert_eq!(origin(-1919, 1., -1920., 0., WIDTH), -1916.);
        assert_eq!(origin(0, 1., 0., 200., height(false)), 4.);
    }
    #[test]
    fn dns_fits_work_area() {
        assert_eq!(list_height(1080.), 180.);
        assert_eq!(list_height(632.), 110.);
        assert_eq!(list_height(512.), 0.);
        let h = height(true) + list_height(632.);
        assert_eq!(origin(900, 1.25, 0., 632., h), 4.);
    }
    #[test]
    fn only_running_owned_services() {
        assert_eq!(targets(true, true, Some(12)), None);
        assert_eq!(targets(false, false, None), None);
        assert_eq!(
            targets(false, true, None),
            Some(Targets {
                zap: true,
                tg: None
            })
        );
        assert_eq!(
            targets(false, false, Some(9)),
            Some(Targets {
                zap: false,
                tg: Some(9)
            })
        );
    }
}
