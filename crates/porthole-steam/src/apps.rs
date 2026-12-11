//! ISteamApps by hand. The crate's accessor asks for version 009 only, and a client that withholds
//! it (about 1% of users, every one "up to date") hands the wrappers a null. 008 differs from 009
//! only in GetBetaInfo's signature, which nothing here calls, so it serves as the fallback.

use std::ffi::{CStr, c_char};

use steamworks_sys as sys;

const V009: &[u8] = b"STEAMAPPS_INTERFACE_VERSION009\0";
const V008: &[u8] = b"STEAMAPPS_INTERFACE_VERSION008\0";
/// Set to anything but "0" to pretend the client has no 009, so the fallback can be exercised.
pub const FAKE_MISSING_009_ENV: &str = "PORTHOLE_FAKE_MISSING_APPS009";

pub struct Apps {
    ptr: *mut sys::ISteamApps,
    pub version: u8,
}

impl Apps {
    /// Looked up fresh each time: the table is cached inside steam_api, and a stale pointer across a
    /// re-init is not worth the saved call. None when the client serves neither version.
    pub fn find() -> Option<Apps> {
        // SAFETY: GetHSteamUser reads a cached handle; FindOrCreateUserInterface only looks up the
        // cached interface table (null when Steam is not ready) and the version strings are static.
        let user = unsafe { sys::SteamAPI_GetHSteamUser() };
        let lookup = |version: &[u8]| unsafe {
            sys::SteamInternal_FindOrCreateUserInterface(user, version.as_ptr() as *const c_char).cast::<sys::ISteamApps>()
        };
        let fake_missing =
            std::env::var_os(FAKE_MISSING_009_ENV).is_some_and(|v| !v.is_empty() && v != "0");
        if !fake_missing {
            let ptr = lookup(V009);
            if !ptr.is_null() {
                return Some(Apps { ptr, version: 9 });
            }
        }
        let ptr = lookup(V008);
        (!ptr.is_null()).then_some(Apps { ptr, version: 8 })
    }

    pub fn fallback(&self) -> bool {
        self.version == 8
    }

    // SAFETY (each call below): `ptr` came back non-null from the interface table for this process's
    // user, and the flat functions dispatch through vtable slots that 008 and 009 share.

    pub fn is_subscribed_app(&self, app_id: u32) -> bool {
        unsafe { sys::SteamAPI_ISteamApps_BIsSubscribedApp(self.ptr, app_id) }
    }

    pub fn is_dlc_installed(&self, app_id: u32) -> bool {
        unsafe { sys::SteamAPI_ISteamApps_BIsDlcInstalled(self.ptr, app_id) }
    }

    pub fn earliest_purchase_unix_time(&self, app_id: u32) -> u32 {
        unsafe { sys::SteamAPI_ISteamApps_GetEarliestPurchaseUnixTime(self.ptr, app_id) }
    }

    pub fn app_build_id(&self) -> i32 {
        unsafe { sys::SteamAPI_ISteamApps_GetAppBuildId(self.ptr) }
    }

    /// None off any beta branch.
    pub fn current_beta_name(&self) -> Option<String> {
        let mut buf = [0 as c_char; 256];
        let on_beta = unsafe {
            sys::SteamAPI_ISteamApps_GetCurrentBetaName(self.ptr, buf.as_mut_ptr(), buf.len() as i32)
        };
        on_beta.then(|| unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bindings bump that moves the SDK past 009 must revisit the fallback chain, not skip it.
    #[test]
    fn the_preferred_version_is_the_one_the_bindings_were_built_for() {
        assert_eq!(V009, sys::STEAMAPPS_INTERFACE_VERSION);
        assert_eq!(V008.len(), V009.len());
    }
}
