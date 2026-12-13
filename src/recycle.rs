use std::{
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::E_ABORT,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    },
    UI::Shell::{
        FOF_NO_CONNECTED_ELEMENTS, FOF_NOERRORUI, FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE,
        FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
        IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
};
use windows_core::{HRESULT, HSTRING, PCWSTR, Ref, Result as WinResult, implement};

pub type Check = Box<dyn Fn(&Path) -> bool + Send + Sync>;

pub fn send(paths: &[PathBuf], check: Check) -> Result<(), String> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| !p.is_absolute() || p.parent().is_none())
    {
        return Err("Choose a file or cache folder first.".into());
    }
    // SAFETY: This worker owns its STA. All shell interfaces drop before CoUninitialize.
    let result = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("Could not start Windows cleanup. {e}"))?;
        let result = perform(paths, check);
        CoUninitialize();
        result
    };
    result.map_err(|e| format!("Cleanup stopped. Check the Recycle Bin before retrying. {e}"))?;
    if paths
        .iter()
        .any(|path| !matches!(path.try_exists(), Ok(false)))
    {
        return Err("Some items remain or were recreated. Refresh to check them.".into());
    }
    Ok(())
}

fn perform(paths: &[PathBuf], check: Check) -> WinResult<()> {
    let sink: IFileOperationProgressSink = RecycleOnly(check).into();
    // SAFETY: COM is initialized on this thread and all paths and interfaces live through their calls.
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOF_NO_CONNECTED_ELEMENTS
                | FOF_WANTNUKEWARNING
                | FOF_NOERRORUI
                | FOFX_EARLYFAILURE,
        )?;
        for path in paths {
            let name = HSTRING::from(path.as_path());
            let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
            operation.DeleteItem(&item, &sink)?;
        }
        operation.PerformOperations()?;
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Err(E_ABORT.into());
        }
    }
    Ok(())
}

fn require_recycling(flags: u32) -> WinResult<()> {
    if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
        return Err(E_ABORT.into());
    }
    Ok(())
}

#[implement(IFileOperationProgressSink)]
struct RecycleOnly(Check);

// The shell requires every callback even for delete-only operations.
macro_rules! ignore_events {
    ($($name:ident($($arg:ty),*);)*) => {
        $(fn $name(&self, $(_: $arg),*) -> WinResult<()> { Ok(()) })*
    };
}

type Item<'a> = Ref<'a, IShellItem>;

impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, item: Item<'_>) -> WinResult<()> {
        require_recycling(flags)?;
        // Shell prompts can leave a long gap between review and the actual move.
        let path = unsafe {
            let name = item.ok()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(std::ffi::OsString::from_wide(name.as_wide()));
            CoTaskMemFree(Some(name.0.cast()));
            path
        };
        if !(self.0)(&path) {
            return Err(E_ABORT.into());
        }
        Ok(())
    }

    fn PostDeleteItem(&self, _: u32, _: Item<'_>, status: HRESULT, _: Item<'_>) -> WinResult<()> {
        status.ok()
    }

    ignore_events! {
        StartOperations();
        FinishOperations(HRESULT);
        PreRenameItem(u32, Item<'_>, &PCWSTR);
        PostRenameItem(u32, Item<'_>, &PCWSTR, HRESULT, Item<'_>);
        PreMoveItem(u32, Item<'_>, Item<'_>, &PCWSTR);
        PostMoveItem(u32, Item<'_>, Item<'_>, &PCWSTR, HRESULT, Item<'_>);
        PreCopyItem(u32, Item<'_>, Item<'_>, &PCWSTR);
        PostCopyItem(u32, Item<'_>, Item<'_>, &PCWSTR, HRESULT, Item<'_>);
        PreNewItem(u32, Item<'_>, &PCWSTR);
        PostNewItem(u32, Item<'_>, &PCWSTR, &PCWSTR, u32, HRESULT, Item<'_>);
        UpdateProgress(u32, u32);
        ResetTimer();
        PauseTimer();
        ResumeTimer();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_permanent_delete_and_empty_or_relative_selection() {
        assert!(require_recycling(0).is_err());
        assert!(require_recycling(1).is_err());
        assert!(require_recycling(TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 | 1).is_ok());
        assert!(send(&[], Box::new(|_| false)).is_err());
        assert!(send(&["relative".into()], Box::new(|_| false)).is_err());
        assert!(send(&[r"C:\".into()], Box::new(|_| false)).is_err());
    }

    #[test]
    #[ignore = "manual shell confirmation for one newly created scratch file"]
    fn recycle_disposable_file() {
        let path =
            std::env::temp_dir().join(format!("disklens-recycle-{}.tmp", std::process::id()));
        std::fs::File::create_new(&path).unwrap();
        let expected = path.clone();
        send(
            std::slice::from_ref(&path),
            Box::new(move |p| p == expected),
        )
        .unwrap();
        assert!(!path.try_exists().unwrap());
    }
}
