pub mod apps;
pub mod diag;
pub mod input;
pub mod ice;
mod link;
mod resume;
mod standby;
mod swap;
pub mod rate;
pub mod server;
pub mod share_code;
pub mod transport;

pub use share_code::{
    decode_lobby_code, decode_server_code, encode_access_code, encode_lobby_code, encode_server_code,
    encode_static_code, encode_token, parse_access_code,
};
pub use transport::parse_connect_lobby;

/// Faults inside libsteam_api by calling a real Steam export with a bogus interface pointer, so
/// porthole --crash-test exercises the native crash handler with the fault in Steam's code, not ours.
pub fn crash_inside_steam() -> ! {
    // The raw C entry on purpose, not steamworks-sys's binding; verified in steam_api_flat.h.
    unsafe extern "C" {
        fn SteamAPI_ISteamFriends_GetSmallFriendAvatar(
            interface: *mut core::ffi::c_void,
            steam_id: u64,
        ) -> core::ffi::c_int;
    }
    // Non-null so Steam's own null-checks don't catch it; the crash lands on the vtable read.
    let bad = 0xDEAD_BEEF_usize as *mut core::ffi::c_void;
    // SAFETY: intentionally unsound - this is a crash-test hook and must not return.
    unsafe { SteamAPI_ISteamFriends_GetSmallFriendAvatar(bad, 0) };
    std::process::abort();
}
