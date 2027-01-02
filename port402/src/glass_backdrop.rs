//! Native background compositing. No window enumeration, screen capture, image
//! polling or access to the user's wallpaper file. Windows owns the blur.
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Material {
    #[default]
    Live,
    Wallpaper,
    Original,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tint {
    Clear,
    #[default]
    Balanced,
    Dense,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Style {
    pub material: Material,
    pub tint: Tint,
    pub light: bool,
}

impl Style {
    pub fn from_settings(settings: &Value) -> Self {
        Self {
            material: match settings["glassBackground"].as_str() {
                Some("wallpaper") => Material::Wallpaper,
                Some("original") => Material::Original,
                _ => Material::Live,
            },
            tint: match settings["glassDensity"].as_str() {
                Some("clear") => Tint::Clear,
                Some("dense") => Tint::Dense,
                _ => Tint::Balanced,
            },
            light: settings["light"] == true,
        }
    }

    /// The small auxiliary windows contain lists and form fields. Keep
    /// those denser than the home map even with the lightest tint.
    pub fn alpha(self, home: bool, auxiliary: bool) -> u8 {
        if self.material == Material::Original {
            return 255;
        }
        let base: u8 = match (self.light, self.tint) {
            (false, Tint::Clear) => 144,
            (false, Tint::Balanced) => 168,
            (false, Tint::Dense) => 208,
            (true, Tint::Clear) => 159,
            (true, Tint::Balanced) => 181,
            (true, Tint::Dense) => 216,
        };
        let extra = if auxiliary {
            37
        } else if home {
            0
        } else {
            23
        };
        // Mica already includes its own opaque, theme-aware base and tint.
        let discount = if self.material == Material::Wallpaper {
            68
        } else {
            0
        };
        (base - discount + extra).min(241)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Environment {
    pub effects: bool,
    pub contrast: bool,
    pub composition: bool,
    pub saving: bool,
    pub build: u32,
}

impl Environment {
    pub fn choose(self, mut style: Style, economy: bool) -> Style {
        if !self.effects
            || self.contrast
            || !self.composition
            || self.saving
            || economy
            || self.build < 17763
            || style.material == Material::Wallpaper && self.build < 22621
        {
            style.material = Material::Original;
        }
        style
    }

    #[cfg(not(test))]
    pub fn read() -> Self {
        use windows_sys::{
            Win32::{
                Graphics::Dwm::DwmIsCompositionEnabled,
                System::{
                    Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
                    Registry::{
                        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
                        RegGetValueW,
                    },
                },
                UI::{
                    Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
                    WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
                },
            },
            core::w,
        };
        let mut high = HIGHCONTRASTW {
            cbSize: size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let mut power = SYSTEM_POWER_STATUS::default();
        let mut effects = 0u32;
        let mut composition = 0;
        static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let build = *BUILD.get_or_init(|| {
            let mut digits = [0u16; 20];
            let mut size = size_of_val(&digits) as u32;
            // SAFETY: local buffer has size bytes. Registry keys are fixed read-only names.
            let rc = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
                    w!("CurrentBuildNumber"),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    digits.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if rc != 0 {
                return 0;
            }
            let n = digits.iter().position(|v| *v == 0).unwrap_or(digits.len());
            String::from_utf16_lossy(&digits[..n])
                .parse()
                .unwrap_or_default()
        });
        let mut size = size_of_val(&effects) as u32;
        let disabled = matches!(
            std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").as_deref(),
            Ok("1" | "true")
        );
        // SAFETY: all destinations have the documented size and remain live until return.
        // On unsupported systems keep an opaque surface rather than unblurred transparency.
        unsafe {
            let ok = RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("EnableTransparency"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut effects as *mut u32).cast(),
                &mut size,
            );
            Self {
                build,
                effects: ok == 0 && effects == 1,
                contrast: SystemParametersInfoW(
                    SPI_GETHIGHCONTRAST,
                    high.cbSize,
                    (&mut high as *mut HIGHCONTRASTW).cast(),
                    0,
                ) == 0
                    || high.dwFlags & HCF_HIGHCONTRASTON != 0,
                composition: !disabled
                    && DwmIsCompositionEnabled(&mut composition) >= 0
                    && composition != 0,
                saving: GetSystemPowerStatus(&mut power) != 0 && power.SystemStatusFlag == 1,
            }
        }
    }
}

#[cfg(not(test))]
#[derive(Default)]
pub(crate) struct Surface {
    installed: Option<(Material, bool)>,
    actual: Material,
}

#[cfg(not(test))]
impl Surface {
    /// One instance per GPUI window. Never change DWM state on a foreign
    /// window, and never reapply hints on every frame of an animation.
    pub fn apply(&mut self, w: &gpui::Window, mut style: Style, popup: bool) -> Style {
        use gpui::WindowBackgroundAppearance as Background;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Graphics::Dwm::*;
        let key = (style.material, style.light);
        if self.installed == Some(key) {
            style.material = self.actual;
            return style;
        }
        let plain = if popup {
            Background::Transparent
        } else {
            Background::Opaque
        };
        let Some(RawWindowHandle::Win32(handle)) =
            HasWindowHandle::window_handle(w).ok().map(|x| x.as_raw())
        else {
            w.set_background_appearance(plain);
            style.material = Material::Original;
            return style;
        };
        // SAFETY: the HWND was borrowed from this live GPUI window. All
        // attributes below use an input DWORD with no returned pointers.
        let set = |key: i32, value: i32| unsafe {
            DwmSetWindowAttribute(
                handle.hwnd.get() as _,
                key as u32,
                (&value as *const i32).cast(),
                size_of_val(&value) as u32,
            ) >= 0
        };
        // GPUI uses two distinct APIs for Acrylic and Mica. Reset the old
        // one when changing material in place (the HWND remains the same).
        if self.installed.is_some() && self.actual != style.material {
            if self.actual == Material::Wallpaper {
                set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
            }
            w.set_background_appearance(plain);
        }
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(!style.light));
        set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
        set(
            DWMWA_WINDOW_CORNER_PREFERENCE,
            if style.material == Material::Original {
                DWMWCP_DEFAULT
            } else {
                DWMWCP_ROUND
            },
        );
        match style.material {
            Material::Live => w.set_background_appearance(Background::Blurred),
            Material::Wallpaper if set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW) => {
                w.set_background_appearance(Background::MicaBackdrop);
            }
            _ => {
                style.material = Material::Original;
                w.set_background_appearance(plain);
            }
        }
        self.installed = Some(key);
        self.actual = style.material;
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NORMAL: Environment = Environment {
        build: 22621,
        effects: true,
        contrast: false,
        saving: false,
        composition: true,
    };

    #[test]
    fn old_or_unknown_settings_get_safe_live_defaults() {
        for input in [
            json!({}),
            json!({"glassBackground":false, "glassDensity":72}),
            json!({"glassBackground":"future", "glassDensity":"x"}),
        ] {
            let s = Style::from_settings(&input);
            assert_eq!(s.material, Material::Live);
            assert_eq!(s.tint, Tint::Balanced);
            assert_eq!(NORMAL.choose(s, false), s);
        }
    }

    #[test]
    fn windows_accessibility_power_and_application_preferences_take_priority() {
        for material in [Material::Live, Material::Wallpaper] {
            let s = Style {
                material,
                tint: Tint::Clear,
                light: true,
            };
            for env in [
                Environment {
                    effects: false,
                    ..NORMAL
                },
                Environment {
                    contrast: true,
                    ..NORMAL
                },
                Environment {
                    saving: true,
                    ..NORMAL
                },
                Environment {
                    composition: false,
                    ..NORMAL
                },
                Environment {
                    build: 17134,
                    ..NORMAL
                },
            ] {
                assert_eq!(env.choose(s, false).material, Material::Original);
            }
            assert_eq!(NORMAL.choose(s, true).material, Material::Original);
            assert_eq!(NORMAL.choose(s, false), s);
        }
    }

    #[test]
    fn live_is_available_before_windows_11_mica_and_density_is_monotone() {
        let older = Environment {
            build: 19045,
            ..NORMAL
        };
        for light in [true, false] {
            for mode in ["live", "wallpaper", "original"] {
                let mut last = 0;
                for tint in ["clear", "balanced", "dense"] {
                    let s = Style::from_settings(&json!({"glassBackground":mode,
                        "glassDensity":tint, "light": light}));
                    assert_eq!(
                        older.choose(s, false).material == Material::Live,
                        mode == "live"
                    );
                    assert_eq!(NORMAL.choose(s, false).material, s.material);
                    let alpha = s.alpha(true, false);
                    if mode == "original" {
                        assert_eq!(alpha, 255);
                    } else {
                        assert!(alpha > last && alpha < 224);
                        assert!(alpha < s.alpha(false, false));
                        assert!(s.alpha(false, false) <= s.alpha(false, true));
                    }
                    last = alpha;
                }
            }
        }
    }
}
