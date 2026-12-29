//! The owner-only credential-DACL decision (spec §8/SEC-09). Pure: the Win32 layer
//! (kiosk-main/kiosk-launcher) reads the DACL and hands us the read-granting SIDs; the
//! security judgment — only the file's owner, SYSTEM and the app itself may read — lives here so it is
//! host-testable and adversarially covered.

/// The well-known local SYSTEM account.
pub const SYSTEM_SID: &str = "S-1-5-18";

/// True iff every SID granted read is the file's owner, SYSTEM or the account the app runs as
/// (`own_sid`). Any other read grantee (Everyone, BUILTIN\Users, Authenticated Users,
/// Administrators, a stray account) makes the credential NOT owner-only → the caller fails
/// closed. An empty read set is owner-only.
pub fn is_read_owner_only(read_grantee_sids: &[String], owner_sid: &str, own_sid: &str) -> bool {
    read_grantee_sids
        .iter()
        .all(|sid| [owner_sid, SYSTEM_SID, own_sid].contains(&sid.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: &str = "S-1-5-21-1111-2222-3333-1001"; // the kiosk account
    fn v(sids: &[&str]) -> Vec<String> {
        sids.iter().map(|s| s.to_string()).collect()
    }

    /// The usual Windows setup: an administrator owns the file, the kiosk may only read it.
    #[test]
    fn the_account_the_app_runs_as_may_read() {
        let kiosk = "S-1-5-21-1111-2222-3333-1002";
        let readers = v(&[kiosk, SYSTEM_SID]);
        assert!(is_read_owner_only(&readers, OWNER, kiosk));
        assert!(!is_read_owner_only(
            &readers,
            OWNER,
            "S-1-5-21-1111-2222-3333-1003"
        ));
    }
    #[test]
    fn owner_and_system_only_is_owner_only() {
        assert!(is_read_owner_only(&v(&[OWNER, SYSTEM_SID]), OWNER, OWNER));
    }
    #[test]
    fn owner_only_is_owner_only() {
        assert!(is_read_owner_only(&v(&[OWNER]), OWNER, OWNER));
    }
    #[test]
    fn empty_dacl_is_owner_only() {
        assert!(is_read_owner_only(&v(&[]), OWNER, OWNER));
    }
    #[test]
    fn everyone_read_is_a_violation() {
        assert!(!is_read_owner_only(&v(&[OWNER, "S-1-1-0"]), OWNER, OWNER)); // Everyone
    }
    #[test]
    fn builtin_users_read_is_a_violation() {
        assert!(!is_read_owner_only(
            &v(&[OWNER, SYSTEM_SID, "S-1-5-32-545"]),
            OWNER,
            OWNER
        )); // BUILTIN\Users
    }
    #[test]
    fn authenticated_users_read_is_a_violation() {
        assert!(!is_read_owner_only(&v(&["S-1-5-11"]), OWNER, OWNER)); // Authenticated Users
    }
    #[test]
    fn administrators_read_is_a_violation() {
        assert!(!is_read_owner_only(
            &v(&[OWNER, "S-1-5-32-544"]),
            OWNER,
            OWNER
        )); // Administrators != owner
    }
}
