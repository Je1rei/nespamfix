//! Windows desktop shell integration for explicit actions in the scenario editor.
//! Shortcut data is resolved once in the picker. We never execute the link itself.
use super::{Start, program, site};
use std::path::Path;
use windows::{
    Win32::{
        System::{Com::*, Variant::VARIANT},
        UI::Shell::*,
    },
    core::{BSTR, HSTRING, Interface, Result as WinResult},
};

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, String> {
        // SAFETY: all interfaces are local to the COM worker. Each successful
        // initialization, including S_FALSE, is paired with CoUninitialize.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }
            .map_err(|_| "Не удалось подключиться к Проводнику".to_owned())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn read_link(path: &str) -> WinResult<(Vec<u16>, Vec<u16>)> {
    let mut target = vec![0u16; 32768];
    let mut args = vec![0u16; 32768];
    // SAFETY: input is a validated local path, the output buffers have the
    // lengths advertised to the raw shell interfaces by their Rust wrappers.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(&HSTRING::from(path), STGM_READ)?;
        link.GetArguments(&mut args)?;
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
    }
    Ok((target, args))
}
pub(crate) fn pick(path: &str) -> Result<String, String> {
    let Some(stem) = path.get(..path.len().saturating_sub(4)).filter(|_| {
        path.get(path.len().saturating_sub(4)..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".lnk"))
    }) else {
        return program(path).map(str::to_owned);
    };
    if path.len() > 512
        || path.chars().any(char::is_control)
        || crate::processes::local_image(&format!("{stem}.exe")).is_none()
    {
        return Err("Выберите локальный ярлык".into());
    }
    super::ordinary_chain(Path::new(path))?;
    let _apt = Apartment::enter()?;
    let (target, args) =
        read_link(path).map_err(|_| "Не удалось прочитать ярлык. Выберите сам EXE")?;
    if args[0] != 0 {
        return Err("У ярлыка есть параметры. Выберите EXE без аргументов".into());
    }
    let end = target
        .iter()
        .position(|&n| n == 0)
        .ok_or("Слишком длинный путь ярлыка")?;
    let path =
        String::from_utf16(&target[..end]).map_err(|_| "Не удалось прочитать путь ярлыка")?;
    program(&path).map(str::to_owned)
}

fn shell_open(target: &str, folder: &str) -> WinResult<()> {
    // Use Explorer's desktop dispatch just like the WPF client. In particular,
    // a desktop shell error must not launch arbitrary programs as administrator.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let mut hwnd = 0;
        let desktop = windows.FindWindowSW(
            &VARIANT::from(0i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let provider: IServiceProvider = desktop.cast()?;
        let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        let background: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let folder_view: IShellFolderViewDual = background.cast()?;
        let shell: IShellDispatch2 = folder_view.Application()?.cast()?;
        shell.ShellExecute(
            &BSTR::from(target),
            &VARIANT::default(),
            &VARIANT::from(folder),
            &VARIANT::from("open"),
            &VARIANT::from(1i32),
        )
    }
}
pub(crate) fn open(step: &Start) -> Result<(), String> {
    if crate::updates::isolated_guest() {
        return Err("В проверочном профиле внешние программы отключены".into());
    }
    let (target, dir) = match step {
        Start::Site(s) => (site(s)?, ""),
        Start::Program(s) => {
            let p = program(s)?;
            let dir = Path::new(p)
                .parent()
                .and_then(Path::to_str)
                .ok_or("Нет папки программы")?;
            (p.to_owned(), dir)
        }
        Start::Telegram|Start::Vpn|Start::Zapret => return Err("Выберите программу или сайт".into()),
    };
    let _apt = Apartment::enter()?;
    shell_open(&target, dir).map_err(|_| "Проводник не открыл выбранный сайт или программу".into())
}
