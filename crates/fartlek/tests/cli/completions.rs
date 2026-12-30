//! The scripts are not snapshots: every new command changes them.

use std::process::Command;

use crate::harness::fartlek;

#[test]
fn completions_prints_a_script_for_each_shell() {
    for (shell, sign) in [
        ("bash", "complete -F _fartlek"),
        ("zsh", "#compdef fartlek"),
        ("fish", "complete -c fartlek"),
    ] {
        let shown = fartlek(&["completions", shell]).run();
        assert_eq!((shown.code, shown.stderr.as_str()), (0, ""), "{shell}");
        assert!(shown.stdout.contains(sign), "{shell}");
        assert!(shown.stdout.contains("completions"), "{shell}");
    }
}

#[test]
fn completions_work_in_bash() {
    let script = fartlek(&["completions", "bash"]).run().stdout;
    let complete = |words: &str, index: u8| {
        let ask = format!(
            "{script}\nCOMP_WORDS=({words}); COMP_CWORD={index}\n\
             _fartlek fartlek \"${{COMP_WORDS[{index}]}}\" \"${{COMP_WORDS[{index}-1]}}\"\n\
             echo \"${{COMPREPLY[*]}}\""
        );
        let output = Command::new("bash")
            .args(["--norc", "-c", &ask])
            .output()
            .expect("bash");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(complete("fartlek ver", 1), "version");
    assert_eq!(complete("fartlek version --js", 2), "--json");
    assert_eq!(complete("fartlek pre", 1), "", "a hidden command");
}

#[test]
fn completions_for_an_unknown_shell_is_a_wrong_command_line() {
    let shown = fartlek(&["completions", "fsh"]).run();
    assert_eq!(shown.code, 2);
    assert!(shown.stderr.contains("fish"), "{shown}");
}
