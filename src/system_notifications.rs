//! Windows toast permission detection for the notification-channel preference.
use windows::UI::Notifications::NotificationSetting;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, PropertyValue},
    UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier},
    core::Interface as _,
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

pub(crate) const APP_USER_MODEL_ID: &str = "Conduit.Desktop";
pub(crate) const APP_NAME: &str = "Conduit";

/// Match GPUI's unpackaged-app registration before checking the OS setting.
fn register_app() -> std::io::Result<()> {
    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = current_user.create_subkey(format!(
        r"Software\Classes\AppUserModelId\{APP_USER_MODEL_ID}"
    ))?;
    key.set_value("DisplayName", &APP_NAME)
}

/// Unpackaged apps can return ERROR_NOT_FOUND until their first toast is sent.
/// Follow Windows Community Toolkit's PreRegisterIdentityLessApp strategy:
/// suppress the popup, expire it promptly, then remove only our bootstrap toast.
fn initialize_notifier(notifier: &ToastNotifier) -> windows::core::Result<()> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&windows::core::HSTRING::from(
        r#"<toast><visual><binding template="ToastGeneric"><text>Conduit</text></binding></visual></toast>"#,
    ))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetTag(&windows::core::HSTRING::from("conduit-init"))?;
    toast.SetGroup(&windows::core::HSTRING::from("registration"))?;
    toast.SetSuppressPopup(true)?;
    // WinRT DateTime uses 100ns ticks since 1601-01-01.
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let expires = DateTime {
        UniversalTime: (unix.as_secs() as i64 + 11_644_473_600 + 15) * 10_000_000,
    };
    let expires: windows::Foundation::IReference<DateTime> =
        PropertyValue::CreateDateTime(expires)?.cast()?;
    toast.SetExpirationTime(&expires)?;
    notifier.Show(&toast)?;
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(
        &windows::core::HSTRING::from("conduit-init"),
        &windows::core::HSTRING::from("registration"),
        &windows::core::HSTRING::from(APP_USER_MODEL_ID),
    )?;
    Ok(())
}

fn notification_permission(
    initial: windows::core::Result<NotificationSetting>,
    initialize_and_recheck: impl FnOnce() -> windows::core::Result<NotificationSetting>,
) -> bool {
    let setting = match initial {
        Err(error) if error.code().0 == 0x80070490_u32 as i32 => initialize_and_recheck(),
        other => other,
    };
    matches!(setting, Ok(NotificationSetting::Enabled))
}

/// Keep in-app delivery when Windows explicitly disables toasts or a probe fails.
pub(crate) fn enabled() -> bool {
    if register_app().is_err() {
        return false;
    }
    let Ok(notifier) = ToastNotificationManager::CreateToastNotifierWithId(
        &windows::core::HSTRING::from(APP_USER_MODEL_ID),
    ) else {
        return false;
    };
    notification_permission(notifier.Setting(), || {
        initialize_notifier(&notifier)?;
        notifier.Setting()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Registers a real Windows notifier; requires system notifications to be enabled"]
    fn native_notification_registration() {
        assert!(
            enabled(),
            "Windows notification permission must be available after registration"
        );
        assert!(
            enabled(),
            "A second check must not need another bootstrap toast"
        );
    }

    #[test]
    fn first_toast_registration_rechecks_the_actual_permission() {
        for setting in [
            NotificationSetting::Enabled,
            NotificationSetting::DisabledForApplication,
        ] {
            let missing =
                windows::core::Error::from_hresult(windows::core::HRESULT(0x80070490_u32 as i32));
            assert_eq!(
                notification_permission(Err(missing), || Ok(setting)),
                setting == NotificationSetting::Enabled
            );
        }
        let missing =
            || windows::core::Error::from_hresult(windows::core::HRESULT(0x80070490_u32 as i32));
        assert!(!notification_permission(Err(missing()), || Err(missing())));
    }

    #[test]
    fn explicit_permissions_and_other_errors_do_not_send_a_bootstrap_toast() {
        for setting in [
            NotificationSetting::Enabled,
            NotificationSetting::DisabledForApplication,
            NotificationSetting::DisabledForUser,
            NotificationSetting::DisabledByGroupPolicy,
            NotificationSetting::DisabledByManifest,
        ] {
            assert_eq!(
                notification_permission(Ok(setting), || panic!("must not initialize")),
                setting == NotificationSetting::Enabled
            );
        }
        let denied =
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80070005_u32 as i32));
        assert!(!notification_permission(Err(denied), || panic!(
            "must not initialize"
        )));
    }
}
