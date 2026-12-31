//! Runners with a desktop.

use crate::Invalid;
use crate::account::AccountName;
use crate::name::some_of;

/// Refuses a desktop for a runner of a managed account, whose user can never sign in (GUI-3).
pub fn check_desktop(account: &AccountName, is_managed: bool) -> Result<(), Invalid> {
    if !is_managed {
        return Ok(());
    }
    Err(Invalid {
        field: "gui",
        why: format!(
            "the user of the managed account `{account}` can never sign in, so it has no desktop"
        ),
        next:
            "Take an account whose user can sign in. `fartlek account adopt <name> --user <user>` \
               makes one of a user that is there already."
                .to_owned(),
    })
}

/// The warning that goes with new runners with a desktop, if the account then has more than one
/// (GUI-6). `runners` are the names of all that it has then, the new ones included.
pub fn warn_of_one_desktop(account: &str, runners: &[&str]) -> Option<String> {
    if runners.len() < 2 {
        return None;
    }
    Some(format!(
        "{} runners share the desktop of the account `{account}`: {}. It has one mouse, and one window is in \
         front, so their UI tests can disturb each other. To run such tests side by side, give each \
         runner an account of its own.",
        runners.len(),
        some_of(runners)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_3_only_a_user_who_can_sign_in_has_a_desktop() {
        let ci = AccountName::parse("ci").unwrap();
        assert_eq!(check_desktop(&ci, false), Ok(()));
        let refused = check_desktop(&ci, true).unwrap_err();
        assert_eq!(refused.field, "gui");
        assert!(
            refused.why.contains("`ci` can never sign in"),
            "{refused:?}"
        );
        assert!(
            refused.next.contains("fartlek account adopt"),
            "{refused:?}"
        );
    }

    #[test]
    fn gui_6_a_second_runner_on_a_desktop_is_worth_a_warning() {
        assert_eq!(warn_of_one_desktop("desktop", &[]), None);
        assert_eq!(warn_of_one_desktop("desktop", &["mac"]), None);
        let warning = warn_of_one_desktop("desktop", &["mac-1", "mac-2"]).unwrap();
        let begins = "2 runners share the desktop of the account `desktop`: `mac-1` and `mac-2`.";
        assert!(warning.starts_with(begins), "{warning}");
    }
}
