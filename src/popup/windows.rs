//! Desktop Windows Hello needs an HWND owned by this process, even for the CLI.
use super::{Answer, Prompt};
use windows::{
    core::{w, Result, HSTRING},
    Security::Credentials::UI::UserConsentVerificationResult as Verification,
    Win32::{Foundation::HWND, System::WinRT::*, UI::WindowsAndMessaging::*},
};
use windows_future::IAsyncOperation;

fn with_owner(decide: impl FnOnce(HWND) -> Result<Answer>) -> Answer {
    // This thread owns the window for both the question and the Windows Hello
    // prompt. Neither the caller's console nor another app can be the parent.
    unsafe {
        if RoInitialize(RO_INIT_MULTITHREADED).is_err() {
            return Answer::Unavailable;
        }
        let result = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Asqu"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .and_then(|owner| {
            let result = decide(owner);
            let _ = DestroyWindow(owner);
            result
        });
        RoUninitialize();
        result.unwrap_or(Answer::Unavailable)
    }
}

pub(crate) fn show(p: &Prompt) -> Answer {
    with_owner(|owner| unsafe { decide(owner, p) })
}

pub(crate) fn verify(reason: &str) -> Answer {
    with_owner(|owner| unsafe { verify_for_window(owner, reason) })
}

unsafe fn decide(owner: HWND, p: &Prompt) -> Result<Answer> {
    let body = HSTRING::from(format!(
        "{}\n\n{}? Choose No to leave the work separate.",
        p.message(),
        p.action
    ));
    let button = MessageBoxW(
        Some(owner),
        &body,
        w!("Asqu"),
        MB_YESNO | MB_DEFBUTTON2 | MB_SETFOREGROUND,
    );
    if button != IDYES {
        return Ok(if button == IDNO {
            Answer::Cancelled
        } else {
            Answer::Unavailable
        });
    }
    verify_for_window(owner, &p.reason)
}

unsafe fn verify_for_window(owner: HWND, reason: &str) -> Result<Answer> {
    let factory: IUserConsentVerifierInterop =
        RoGetActivationFactory(&HSTRING::from("Windows.Security.Credentials.UI.UserConsentVerifier"))?;
    let check: IAsyncOperation<Verification> =
        factory.RequestVerificationForWindowAsync(owner, &HSTRING::from(reason))?;
    Ok(match check.join()? {
        Verification::Verified => Answer::Verified,
        Verification::Canceled | Verification::RetriesExhausted => Answer::Cancelled,
        _ => Answer::Unavailable,
    })
}
