//! Lobby share codes: Crockford base32 of the lobby id, so a code looks friendly and decodes
//! directly back to the lobby (no lobby search, which matters on the shared test App ID).
//!
//! Steam lobby ids share the same high bits (universe, type, instance flags); only the low 32-bit
//! account id varies, so we encode just those and OR the constant high bits back on when decoding.

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
// universe=public(1), type=chat(8), instance=0x60000 lobby flags.
const LOBBY_HIGH: u64 = 0x0186_0000_0000_0000;

pub fn encode_lobby_code(lobby_id: u64) -> String {
    debug_assert_eq!(lobby_id & !0xFFFF_FFFF, LOBBY_HIGH, "not a lobby id");
    encode_full(lobby_id & 0xFFFF_FFFF)
}

pub fn decode_lobby_code(code: &str) -> Option<u64> {
    let trimmed = code.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return None;
    }
    let raw = decode_full(&trimmed)?;
    if raw > 0xFFFF_FFFF {
        return None;
    }
    Some(LOBBY_HIGH | raw)
}

// A "static" (permanent) code encodes the host's own Steam id, not a lobby. Account ids share
// constant high bits too, so only the low 32 vary; bit 32 marks it, keeping its range clear of a
// lobby code (no collision).
const INDIVIDUAL_HIGH: u64 = 0x0110_0001_0000_0000;
const STATIC_MARK: u64 = 0x1_0000_0000;

pub fn encode_static_code(steam_id: u64) -> String {
    encode_full(STATIC_MARK | (steam_id & 0xFFFF_FFFF))
}

pub fn decode_static_code(code: &str) -> Option<u64> {
    let trimmed = code.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return None;
    }
    let raw = decode_full(&trimmed)?;
    // Exactly the marker bit plus a 32-bit account id, nothing higher.
    if raw >> 33 != 0 || raw & STATIC_MARK == 0 {
        return None;
    }
    Some(INDIVIDUAL_HIGH | (raw & 0xFFFF_FFFF))
}

// A "server code" names an anonymous or token-logged-in host: a game server id. Its universe is
// always public and its type one of two, so a bit carries the type; instance and account are its
// identity. The encoder takes the shortest form that holds the id, each in a range of its own:
//   7 chars  bit 33: a persistent (token) server, instance 0, so only its account id
//  10 chars  bit 49: type bit 48, an instance under 2^16 in bits 32..47, account id
//  11 chars  bit 54: type bit 52, the whole 20-bit instance, account id
//  13 chars  bit 62: the low 56 bits whole, as before short codes; still read
const PERSISTENT_MARK: u64 = 1 << 33;
const SHORT_MARK: u64 = 1 << 49;
const SHORT_INSTANCE_BITS: u32 = 16;
const COMPACT_MARK: u64 = 1 << 54;
const SERVER_MARK: u64 = 1 << 62;
const UNIVERSE_PUBLIC: u64 = 1 << 56;
const TYPE_GAME_SERVER: u64 = 3;
const TYPE_ANON_GAME_SERVER: u64 = 4;
const ACCOUNT: u64 = 0xFFFF_FFFF;

pub fn encode_server_code(steam_id: u64) -> String {
    let kind = (steam_id >> 52) & 0xF;
    // Not a game server: the old form, which no decoder reads as one.
    if kind != TYPE_GAME_SERVER && kind != TYPE_ANON_GAME_SERVER {
        return encode_full(SERVER_MARK | (steam_id & (UNIVERSE_PUBLIC - 1)));
    }
    let anon = u64::from(kind == TYPE_ANON_GAME_SERVER);
    let instance = (steam_id >> 32) & 0xF_FFFF;
    let account = steam_id & ACCOUNT;
    let raw = if anon == 0 && instance == 0 {
        PERSISTENT_MARK | account
    } else if instance >> SHORT_INSTANCE_BITS == 0 {
        SHORT_MARK | (anon << 48) | (instance << 32) | account
    } else {
        COMPACT_MARK | (anon << 52) | (instance << 32) | account
    };
    encode_full(raw)
}

pub fn decode_server_code(code: &str) -> Option<u64> {
    let trimmed = code.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return None;
    }
    let raw = decode_full(&trimmed)?;
    let server = |anon: u64, instance: u64, account: u64| {
        let kind = if anon == 1 { TYPE_ANON_GAME_SERVER } else { TYPE_GAME_SERVER };
        UNIVERSE_PUBLIC | (kind << 52) | (instance << 32) | account
    };
    if raw >> 34 == 0 && raw & PERSISTENT_MARK != 0 {
        return Some(server(0, 0, raw & ACCOUNT));
    }
    if raw >> 50 == 0 && raw & SHORT_MARK != 0 {
        return Some(server((raw >> 48) & 1, (raw >> 32) & 0xFFFF, raw & ACCOUNT));
    }
    if raw >> 55 == 0 && raw & COMPACT_MARK != 0 && raw & (1 << 53) == 0 {
        return Some(server((raw >> 52) & 1, (raw >> 32) & 0xF_FFFF, raw & ACCOUNT));
    }
    let marked = raw & (TEMP_MARK | SERVER_MARK) == SERVER_MARK && (raw >> 56) & 0x3F == 0;
    if !marked || !matches!((raw >> 52) & 0xF, 3 | 4) {
        return None;
    }
    Some(UNIVERSE_PUBLIC | (raw & (UNIVERSE_PUBLIC - 1)))
}

// Folds the host's Steam id and a 31-bit access token into one blob (bit 63 marks it, token in
// bits 32..63 XORed over the account bits so the static code isn't a readable prefix). Hides the
// static code from casual eyes only; NOT a secrecy guarantee.
const TEMP_MARK: u64 = 1 << 63;
const TEMP_TOKEN_MASK: u64 = 0x7FFF_FFFF;
/// What a window makes for a host without a Steam account: 20 bits, four characters. The host's
/// limit on wrong passwords is what keeps it from being guessed.
pub const SHORT_TOKEN_MASK: u64 = 0xF_FFFF;

pub fn encode_access_code(steam_id: u64, token: &str) -> String {
    let bits = token_bits(token);
    // An anonymous host's id varies above the low 32 bits, so it travels whole.
    if crate::transport::is_game_server(steam_id) {
        let server = encode_server_code(steam_id);
        // A short token rides behind the server code as four characters; a longer one after a dash.
        if bits != 0 && bits <= SHORT_TOKEN_MASK {
            let tail: String = (0..4).rev().map(|i| ALPHABET[((bits >> (5 * i)) & 31) as usize] as char).collect();
            return format!("{server}{tail}");
        }
        return format!("{server}-{}", encode_token(bits));
    }
    let account = steam_id & 0xFFFF_FFFF;
    encode_full(TEMP_MARK | (bits << 32) | (account ^ bits))
}

/// Unfolds a temporary code into (host steam id, access token), or None. The token returns in
/// canonical form, matching what the host set, so it feeds the challenge verbatim.
pub fn parse_access_code(code: &str) -> Option<(u64, String)> {
    let trimmed = code.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((server, token)) = trimmed.split_once('-') {
        let bits = token_bits(token);
        return (bits != 0).then(|| decode_server_code(server).map(|host| (host, encode_token(bits)))).flatten();
    }
    // Server code plus four token characters: 11, 14, 15 or 17 long, and the front must be a
    // server code written the way the encoder writes it.
    if trimmed.len() > 4 && trimmed.is_ascii() {
        let (server, tail) = trimmed.split_at(trimmed.len() - 4);
        let bits = token_bits(tail);
        if bits != 0
            && let Some(host) = decode_server_code(server)
            && encode_server_code(host) == server
        {
            return Some((host, encode_token(bits)));
        }
    }
    let raw = decode_full(&trimmed)?;
    if raw & TEMP_MARK == 0 {
        return None;
    }
    let bits = (raw >> 32) & TEMP_TOKEN_MASK;
    let account = (raw & 0xFFFF_FFFF) ^ bits;
    Some((INDIVIDUAL_HIGH | account, encode_token(bits)))
}

/// A token's canonical string (Crockford base32 of its 31-bit value). Both the password the host
/// accepts and the value folded into a temporary code go through this, so they always match.
pub fn encode_token(bits: u64) -> String {
    encode_full(bits & TEMP_TOKEN_MASK)
}

/// The 31 token bits behind a token string; 0 for an empty or unparseable token.
pub fn token_value(token: &str) -> u64 {
    token_bits(token)
}

fn token_bits(token: &str) -> u64 {
    decode_full(token.trim()).unwrap_or(0) & TEMP_TOKEN_MASK
}

fn encode_full(lobby_id: u64) -> String {
    let mut out = [0u8; 13];
    let mut value = lobby_id;
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(value & 31) as usize];
        value >>= 5;
    }
    let start = out.iter().position(|&c| c != b'0').unwrap_or(out.len() - 1);
    String::from_utf8_lossy(&out[start..]).into_owned()
}

fn decode_full(code: &str) -> Option<u64> {
    if code.is_empty() || code.len() > 13 {
        return None;
    }
    let mut value: u64 = 0;
    for c in code.bytes() {
        let digit = match c.to_ascii_uppercase() {
            b'O' => 0,
            b'I' | b'L' => 1,
            c => ALPHABET.iter().position(|&a| a == c)? as u8,
        };
        if value >> 59 != 0 {
            return None;
        }
        value = (value << 5) | u64::from(digit);
    }
    Some(value)
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_anonymous_hosts_temporary_code_keeps_its_whole_id() {
        let host = UNIVERSE_PUBLIC | (4 << 52) | (0x1F2 << 32) | 0x8765_4321;
        assert!(crate::transport::is_game_server(host));
        let code = encode_access_code(host, "K7Q2M");
        assert!(code.contains('-'), "{code}");
        let (back, token) = parse_access_code(&code).expect("a temporary code");
        assert_eq!(back, host);
        assert_eq!(token, encode_token(token_bits("K7Q2M")));
        assert_eq!(parse_access_code(&code.to_lowercase()).map(|(h, _)| h), Some(host));
        assert!(parse_access_code(&format!("{}-", encode_server_code(host))).is_none(), "no token, no code");
    }

    #[test]
    fn a_short_token_rides_behind_the_server_code_without_a_dash() {
        let anon = |instance: u64| UNIVERSE_PUBLIC | (4 << 52) | (instance << 32) | 0x8765_4321;
        let persistent = UNIVERSE_PUBLIC | (3 << 52) | 0x0012_3456;
        for (host, len) in [(persistent, 11), (anon(0x1F2), 14), (anon(0xF_1234), 15)] {
            for bits in [1u64, 0x8_0001, SHORT_TOKEN_MASK] {
                let token = encode_token(bits);
                let code = encode_access_code(host, &token);
                assert_eq!(code.len(), len, "{code}");
                assert!(!code.contains('-'), "{code}");
                assert_eq!(parse_access_code(&code), Some((host, token.clone())), "{code}");
                assert_eq!(parse_access_code(&code.to_lowercase()), Some((host, token)), "{code}");
            }
            // The plain server code is not read as another host with a token.
            assert_eq!(parse_access_code(&encode_server_code(host)), None);
            assert_eq!(decode_server_code(&encode_server_code(host)), Some(host));
        }
        // An individual's temporary code keeps its own form.
        let player = INDIVIDUAL_HIGH | 0x1234_5678;
        assert_eq!(parse_access_code(&encode_access_code(player, "K7Q2M")).map(|(h, _)| h), Some(player));
    }

    #[test]
    fn a_temporary_code_round_trips_to_its_host_and_token() {
        let host = INDIVIDUAL_HIGH | 0x1234_5678;
        let code = encode_access_code(host, "K7Q2M");
        let (back, token) = parse_access_code(&code).expect("a temporary code");
        assert_eq!(back, host);
        assert_eq!(encode_access_code(back, &token), code);
    }

    use super::*;

    #[test]
    fn full_roundtrips() {
        for id in [1u64, 480, 109775240987654321, u64::MAX] {
            assert_eq!(decode_full(&encode_full(id)), Some(id), "id {id}");
        }
    }

    #[test]
    fn lobby_code_roundtrips() {
        for lobby in [109775240917221377u64, 109775240917221378] {
            assert_eq!(lobby & !0xFFFF_FFFF, LOBBY_HIGH, "id {lobby}");
            let code = encode_lobby_code(lobby);
            assert_eq!(decode_lobby_code(&code), Some(lobby));
        }
    }

    #[test]
    fn rejects_codes_that_overflow_the_account_id() {
        assert_eq!(decode_lobby_code("ZZZZZZZZ"), None);
    }

    #[test]
    fn tolerates_confusable_characters_and_case() {
        let lobby = 109775240917221378u64;
        let code = encode_lobby_code(lobby);
        let sloppy = code.to_lowercase().replace('1', "l").replace('0', "o");
        assert_eq!(decode_lobby_code(&sloppy), Some(lobby));
    }

    #[test]
    fn rejects_invalid() {
        assert_eq!(decode_lobby_code(""), None);
        assert_eq!(decode_lobby_code("has spaces in"), None);
        assert_eq!(decode_lobby_code("uuuuuuuu"), None);
    }

    #[test]
    fn static_code_roundtrips_and_never_collides_with_lobby() {
        // Individual SteamID64s (universe 1, type 1, instance 1)
        for steam_id in [76561198000000001u64, 76561198000000002] {
            assert_eq!(steam_id & !0xFFFF_FFFF, INDIVIDUAL_HIGH, "id {steam_id}");
            let code = encode_static_code(steam_id);
            assert_eq!(decode_static_code(&code), Some(steam_id));
            assert_eq!(decode_lobby_code(&code), None);
        }
        let lobby = 109775240917221377u64;
        let lobby_code = encode_lobby_code(lobby);
        assert_eq!(decode_static_code(&lobby_code), None);
        assert_eq!(decode_lobby_code(&lobby_code), Some(lobby));
    }

    #[test]
    fn server_code_roundtrips_and_collides_with_nothing() {
        let anon = |instance: u64, account: u64| UNIVERSE_PUBLIC | (TYPE_ANON_GAME_SERVER << 52) | (instance << 32) | account;
        let persistent = UNIVERSE_PUBLIC | (TYPE_GAME_SERVER << 52);
        let cases = [
            (90297053128687658u64, 10),
            (90293634334720042, 10),
            (persistent | 12345, 7),
            (persistent | ACCOUNT, 7),
            (persistent | (7 << 32) | 99, 10),
            (anon(0, 0), 10),
            (anon(0xFFFF, ACCOUNT), 10),
            (anon(0x1_0000, 0), 11),
            (anon(0xF_FFFF, ACCOUNT), 11),
            (persistent | (0xF_FFFF << 32) | ACCOUNT, 11),
        ];
        for (steam_id, len) in cases {
            assert!(crate::transport::is_game_server(steam_id));
            let code = encode_server_code(steam_id);
            assert_eq!(code.len(), len, "id {steam_id:#x}: {code}");
            assert_eq!(decode_server_code(&code), Some(steam_id), "id {steam_id:#x}");
            assert_eq!(decode_lobby_code(&code), None);
            assert_eq!(decode_static_code(&code), None);
            assert_eq!(parse_access_code(&code), None);
            let sloppy = code.to_lowercase().replace('1', "l").replace('0', "o");
            assert_eq!(decode_server_code(&sloppy), Some(steam_id));
            let temporary = encode_access_code(steam_id, &encode_token(0x1234_5678));
            assert_eq!(parse_access_code(&temporary), Some((steam_id, encode_token(0x1234_5678))));
            // A 13-character code from before short codes still joins.
            let old = encode_full(SERVER_MARK | (steam_id & (UNIVERSE_PUBLIC - 1)));
            assert_eq!(old.len(), 13);
            assert_eq!(decode_server_code(&old), Some(steam_id));
        }
        assert_eq!(decode_server_code(&encode_server_code(76561198000000001)), None);
        assert_eq!(decode_server_code(&encode_static_code(76561198000000001)), None);
        assert_eq!(decode_server_code(&encode_lobby_code(109775240917221377)), None);
        assert_eq!(decode_server_code(&encode_access_code(76561198000000001, &encode_token(7))), None);
        assert_eq!(decode_server_code(&encode_full(COMPACT_MARK | (1 << 53))), None, "a bit no form uses");
        assert_eq!(decode_server_code(""), None);
    }

    #[test]
    fn no_code_reads_as_two_kinds() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for i in 0..200_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // Every length a code can have.
            let code = encode_full(x >> (i % 60));
            let kinds = [
                decode_lobby_code(&code).is_some(),
                decode_static_code(&code).is_some(),
                decode_server_code(&code).is_some(),
                parse_access_code(&code).is_some(),
            ];
            assert!(kinds.iter().filter(|k| **k).count() <= 1, "{code}: {kinds:?}");
            if let Some(id) = decode_server_code(&code) {
                assert_eq!(decode_server_code(&encode_server_code(id)), Some(id), "{code}");
            }
        }
    }

    #[test]
    fn access_code_roundtrips_and_stays_a_short_opaque_blob() {
        let steam_id = 76561198000000001u64;
        let static_code = encode_static_code(steam_id);
        for token in [encode_token(0x0000_0001), encode_token(0x1234_5678), encode_token(TEMP_TOKEN_MASK)] {
            let code = encode_access_code(steam_id, &token);
            assert_eq!(parse_access_code(&code), Some((steam_id, token.clone())));
            assert_eq!(code.len(), 13);
            assert!(!code.starts_with(&static_code), "static code leaked as a prefix: {code}");
            assert_eq!(decode_static_code(&code), None);
            assert_eq!(decode_lobby_code(&code), None);
        }
    }

    #[test]
    fn a_static_code_is_not_a_temporary_one() {
        let code = encode_static_code(76561198000000001);
        assert_eq!(parse_access_code(&code), None);
        assert_eq!(parse_access_code(""), None);
        assert_eq!(parse_access_code("not a code"), None);
    }

    #[test]
    fn access_code_tolerates_confusable_characters_and_case() {
        let steam_id = 76561198000000002u64;
        let token = encode_token(0x0765_4321);
        let code = encode_access_code(steam_id, &token);
        let sloppy = code.to_lowercase().replace('1', "l").replace('0', "o");
        assert_eq!(parse_access_code(&sloppy), Some((steam_id, token)));
    }
}
