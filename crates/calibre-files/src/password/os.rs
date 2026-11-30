// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The OS's own credential store: Windows Credential Manager, the macOS keychain, or the Linux
//! Secret Service over libdbus. Each call opens the store and lets it go again, so nothing of it
//! outlives the call: no connection, and no thread. On Linux the session bus is opened first, on
//! its own, so "there is no bus" and "the store on the bus failed" are told apart.

use std::sync::Arc;

use calibre_files_protocol::Password;
use keyring_core::Entry;
use keyring_core::api::CredentialStore as Backend;

use super::{Cleared, CredentialStore, Failure, Secret, StoreError};

const SERVICE: &str = "calibre-files";
const ACCOUNT: &str = "wireless-password";

pub struct OsStore;

impl CredentialStore for OsStore {
    fn get(&self) -> Result<Option<Password>, StoreError> {
        match entry()?.get_password() {
            Ok(stored) => Password::new(&stored)
                .map(Some)
                .ok_or(StoreError::Failed(Failure::Unusable)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(classify(&error)),
        }
    }

    fn set(&self, secret: &Secret) -> Result<(), StoreError> {
        entry()?
            .set_password(secret.expose())
            .map_err(|error| classify(&error))
    }

    fn clear(&self) -> Result<Cleared, StoreError> {
        match entry()?.delete_credential() {
            Ok(()) => Ok(Cleared::Removed),
            Err(keyring_core::Error::NoEntry) => Ok(Cleared::NothingStored),
            Err(error) => Err(classify(&error)),
        }
    }
}

fn entry() -> Result<Entry, StoreError> {
    session_bus()?;
    backend()
        .and_then(|store| Entry::new_in_store(&store, SERVICE, ACCOUNT))
        .map_err(|error| classify(&error))
}

/// `keyring_core::Error` is non-exhaustive, so a variant added upstream lands in `Other`.
fn classify(error: &keyring_core::Error) -> StoreError {
    match error {
        keyring_core::Error::NoDefaultStore => StoreError::Unavailable,
        keyring_core::Error::NotSupportedByStore(_) => StoreError::Failed(Failure::Unsupported),
        keyring_core::Error::NoStorageAccess(_) => StoreError::Failed(Failure::Locked),
        keyring_core::Error::PlatformFailure(platform) if store_failure_is_no_store(platform) => {
            StoreError::Unavailable
        }
        keyring_core::Error::PlatformFailure(_) => StoreError::Failed(Failure::Platform),
        keyring_core::Error::NoEntry
        | keyring_core::Error::BadEncoding(_)
        | keyring_core::Error::BadDataFormat(..)
        | keyring_core::Error::BadStoreFormat(_)
        | keyring_core::Error::Ambiguous(_) => StoreError::Failed(Failure::Unusable),
        keyring_core::Error::TooLong(..) | keyring_core::Error::Invalid(..) => {
            StoreError::Failed(Failure::Refused)
        }
        _ => StoreError::Failed(Failure::Other),
    }
}

/// Where a D-Bus error came from: opening the session bus, or the store once the bus was open.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Bus,
    Store,
}

/// The session bus's address names a socket that isn't there.
#[cfg(target_os = "linux")]
const NO_SESSION_BUS: &str = "org.freedesktop.DBus.Error.FileNotFound";

/// No session bus is set, and with no display none can be autolaunched: a headless machine.
#[cfg(target_os = "linux")]
const NO_BUS_TO_AUTOLAUNCH: &str = "org.freedesktop.DBus.Error.NotSupported";

/// No session bus is set, and `dbus-launch` couldn't start one.
#[cfg(target_os = "linux")]
const AUTOLAUNCH_FAILED: &str = "org.freedesktop.DBus.Error.Spawn.ExecFailed";

/// Nothing on the session bus provides the Secret Service, as on WSL.
#[cfg(target_os = "linux")]
const NO_SECRET_SERVICE: &str = "org.freedesktop.DBus.Error.ServiceUnknown";

/// Whether the error `name` raised at `stage` means there's no store here. Only these do; any
/// other failure, a locked or refusing keyring among them, is surfaced rather than worked around.
/// The same name can mean different things: a live store that refuses an algorithm answers
/// `NotSupported` too.
#[cfg(target_os = "linux")]
fn no_store_here(stage: Stage, name: &str) -> bool {
    matches!(
        (stage, name),
        (
            Stage::Bus,
            NO_SESSION_BUS | NO_BUS_TO_AUTOLAUNCH | AUTOLAUNCH_FAILED
        ) | (Stage::Store, NO_SECRET_SERVICE)
    )
}

/// Open the session bus and let it go: no bus is no store, and the store is never asked.
#[cfg(target_os = "linux")]
fn session_bus() -> Result<(), StoreError> {
    dbus::blocking::Connection::new_session()
        .map(drop)
        .map_err(|error| {
            if error
                .name()
                .is_some_and(|name| no_store_here(Stage::Bus, name))
            {
                StoreError::Unavailable
            } else {
                StoreError::Failed(Failure::Platform)
            }
        })
}

#[cfg(not(target_os = "linux"))]
fn session_bus() -> Result<(), StoreError> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn store_failure_is_no_store(platform: &keyring_core::error::PlatformError) -> bool {
    match platform.downcast_ref::<dbus_secret_service::Error>() {
        Some(dbus_secret_service::Error::Dbus(error)) => error
            .name()
            .is_some_and(|name| no_store_here(Stage::Store, name)),
        Some(_) | None => false,
    }
}

#[cfg(not(target_os = "linux"))]
fn store_failure_is_no_store(_: &keyring_core::error::PlatformError) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn backend() -> keyring_core::Result<Arc<Backend>> {
    dbus_secret_service_keyring_store::Store::new().map(|store| store as Arc<Backend>)
}

#[cfg(windows)]
fn backend() -> keyring_core::Result<Arc<Backend>> {
    windows_native_keyring_store::Store::new().map(|store| store as Arc<Backend>)
}

#[cfg(target_os = "macos")]
fn backend() -> keyring_core::Result<Arc<Backend>> {
    apple_native_keyring_store::keychain::Store::new().map(|store| store as Arc<Backend>)
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn backend() -> keyring_core::Result<Arc<Backend>> {
    Err(keyring_core::Error::NoDefaultStore)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use rstest::rstest;

    use super::{
        AUTOLAUNCH_FAILED, Failure, NO_BUS_TO_AUTOLAUNCH, NO_SECRET_SERVICE, NO_SESSION_BUS, Stage,
        StoreError, classify, no_store_here,
    };

    const ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";

    #[rstest]
    #[case::bus_socket_missing(Stage::Bus, NO_SESSION_BUS, true)]
    #[case::bus_none_to_autolaunch(Stage::Bus, NO_BUS_TO_AUTOLAUNCH, true)]
    #[case::bus_autolaunch_failed(Stage::Bus, AUTOLAUNCH_FAILED, true)]
    #[case::bus_no_secret_service(Stage::Bus, NO_SECRET_SERVICE, false)]
    #[case::bus_access_denied(Stage::Bus, ACCESS_DENIED, false)]
    #[case::store_no_secret_service(Stage::Store, NO_SECRET_SERVICE, true)]
    #[case::store_refuses_an_algorithm(Stage::Store, NO_BUS_TO_AUTOLAUNCH, false)]
    #[case::store_socket_missing(Stage::Store, NO_SESSION_BUS, false)]
    #[case::store_autolaunch_failed(Stage::Store, AUTOLAUNCH_FAILED, false)]
    #[case::store_access_denied(Stage::Store, ACCESS_DENIED, false)]
    #[case::store_timed_out(Stage::Store, "org.freedesktop.DBus.Error.Timeout", false)]
    #[case::store_a_prefix_of_a_known_name(
        Stage::Store,
        "org.freedesktop.DBus.Error.Service",
        false
    )]
    fn which_names_mean_no_store_depends_on_where_they_were_raised(
        #[case] stage: Stage,
        #[case] name: &str,
        #[case] no_store: bool,
    ) {
        assert_eq!(no_store_here(stage, name), no_store);
    }

    fn from_the_store(name: &str) -> keyring_core::Error {
        keyring_core::Error::PlatformFailure(Box::new(dbus_secret_service::Error::Dbus(
            dbus::Error::new_custom(name, "from the test"),
        )))
    }

    #[rstest]
    #[case::no_secret_service(NO_SECRET_SERVICE, StoreError::Unavailable)]
    #[case::refuses_an_algorithm(NO_BUS_TO_AUTOLAUNCH, StoreError::Failed(Failure::Platform))]
    #[case::access_denied(ACCESS_DENIED, StoreError::Failed(Failure::Platform))]
    fn a_store_error_is_classified_as_raised_by_the_store(
        #[case] name: &str,
        #[case] classified: StoreError,
    ) {
        assert_eq!(classify(&from_the_store(name)), classified);
    }

    #[rstest]
    #[case::locked(dbus_secret_service::Error::Locked)]
    #[case::prompt_dismissed(dbus_secret_service::Error::Prompt)]
    fn a_locked_or_refusing_keyring_is_surfaced(#[case] error: dbus_secret_service::Error) {
        assert_eq!(
            classify(&keyring_core::Error::NoStorageAccess(Box::new(error))),
            StoreError::Failed(Failure::Locked)
        );
    }

    #[test]
    fn no_default_store_is_no_store_but_an_unsupported_operation_is_surfaced() {
        assert_eq!(
            classify(&keyring_core::Error::NoDefaultStore),
            StoreError::Unavailable
        );
        assert_eq!(
            classify(&keyring_core::Error::NotSupportedByStore(
                "from the test".to_owned()
            )),
            StoreError::Failed(Failure::Unsupported)
        );
    }

    #[test]
    fn a_service_error_that_isnt_a_bus_error_is_surfaced() {
        assert_eq!(
            classify(&keyring_core::Error::PlatformFailure(Box::new(
                dbus_secret_service::Error::Unavailable
            ))),
            StoreError::Failed(Failure::Platform)
        );
    }
}
