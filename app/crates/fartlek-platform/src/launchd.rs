//! What launchd is told in a property list, and what it says about a service.
//!
//! This is only text, so it is tested everywhere.

use std::fmt::Write as _;

/// What a property list says about a service. launchd has names for all of it (`launchd.plist(5)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Number(u64),
    Yes,
    List(Vec<String>),
    Texts(Vec<(String, String)>),
}

/// Writes a property list. Refuses text that XML has no way to write, which is most control characters.
pub fn property_list(entries: &[(&str, Value)]) -> Result<String, String> {
    let mut list = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in entries {
        let value = match value {
            Value::Text(text) => string(text)?,
            Value::Number(number) => format!("<integer>{number}</integer>"),
            Value::Yes => "<true/>".to_owned(),
            Value::List(items) => {
                let items: Result<String, _> = items.iter().map(|item| string(item)).collect();
                format!("<array>{}</array>", items?)
            }
            Value::Texts(texts) => {
                let mut inside = String::new();
                for (name, text) in texts {
                    inside += &format!("<key>{}</key>{}", escaped(name)?, string(text)?);
                }
                format!("<dict>{inside}</dict>")
            }
        };
        // Writing to a string cannot fail.
        let _ = writeln!(list, "<key>{}</key>{value}", escaped(key)?);
    }
    list += "</dict>\n</plist>\n";
    Ok(list)
}

fn string(text: &str) -> Result<String, String> {
    Ok(format!("<string>{}</string>", escaped(text)?))
}

fn escaped(text: &str) -> Result<String, String> {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe += "&amp;",
            '<' => safe += "&lt;",
            '>' => safe += "&gt;",
            // As it is, a reader would make a line feed of it.
            '\r' => safe += "&#13;",
            '\t' | '\n' => safe.push(c),
            c if c.is_control() && c < '\u{7f}' => {
                return Err("a property list cannot hold control characters".to_owned());
            }
            '\u{fffe}' | '\u{ffff}' => {
                return Err("a property list cannot hold every character".to_owned());
            }
            c => safe.push(c),
        }
    }
    Ok(safe)
}

/// What a property list that the system printed says about a key that is true or false. A text cannot be
/// taken for one, because `<` is not written as it is in a text.
pub fn is_true(list: &str, key: &str) -> Option<bool> {
    let (_, rest) = list.split_once(&format!("<key>{key}</key>"))?;
    let rest = rest.trim_start();
    match (rest.starts_with("<true/>"), rest.starts_with("<false/>")) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Whether what `defaults read` said, when it failed, is that nobody ever set this. macOS 26 and 27 word it
/// differently.
pub fn was_never_set(said: &str) -> bool {
    said.contains(" does not exist") || said.contains(" not found")
}

/// Whether `launchctl print gui/<uid>`, when it failed, says that this user is not signed in. It has two
/// ways to say so, and which one it is depends on whether anything runs as the user: a runner's service in
/// the system's domain is enough. Both were seen on macOS 15 and 26.
pub fn is_not_signed_in(code: Option<i32>, said: &str) -> bool {
    const NO_SUCH_DOMAIN: (i32, &str) = (112, "Could not find domain");
    const NO_DESKTOP: (i32, &str) = (125, "Domain does not support specified action");
    [NO_SUCH_DOMAIN, NO_DESKTOP]
        .iter()
        .any(|(its_code, words)| code == Some(*its_code) || said.contains(words))
}

/// What `launchctl print` says about a service that launchd has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    pub is_running: bool,
    pub process: Option<i32>,
    /// How many times it was started since launchd was given it.
    pub runs: u32,
}

/// Reads it. Apple says that this text may change with any version, so only what is needed is looked
/// for: lines that belong to the service itself, which are indented once.
pub fn read(printed: &str) -> Loaded {
    let mut loaded = Loaded::default();
    for line in printed.lines() {
        let own = line.strip_prefix('\t').filter(|own| !own.starts_with('\t'));
        let Some((name, value)) = own.and_then(|own| own.split_once(" = ")) else {
            continue;
        };
        match name {
            "state" => loaded.is_running = value == "running",
            "pid" => loaded.process = value.parse().ok(),
            "runs" => loaded.runs = value.parse().unwrap_or_default(),
            _ => {}
        }
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shortened from what macOS 27.2.1 said in spike S-1.
    const RUNNING: &str = "system/tech.nickjones.fartlek-spike.boot-plain = {
\tactive count = 1
\tpath = /Library/LaunchDaemons/tech.nickjones.fartlek-spike.boot-plain.plist
\ttype = LaunchDaemon
\tstate = running

\tenvironment = {
\t\tpid = 1
\t\truns = 77
\t}

\tminimum runtime = 10
\truns = 1
\tpid = 5230
\tlast exit code = (never exited)

\tresource coalition = {
\t\tstate = active
\t\tactive count = 1
\t}

\tjob state = running
}
";
    const DYING: &str = "system/tech.nickjones.fartlek-spike.dies = {
\tactive count = 0
\tstate = spawn scheduled
\truns = 9
\tlast exit code = 1

\tresource coalition = {
\t\tstate = active
\t}
}
";

    #[test]
    fn run_35_what_launchd_says_about_a_service_is_read() {
        let running = Loaded {
            is_running: true,
            process: Some(5230),
            runs: 1,
        };
        assert_eq!(read(RUNNING), running);
        let dying = Loaded {
            is_running: false,
            process: None,
            runs: 9,
        };
        assert_eq!(read(DYING), dying);
        assert_eq!(read("Could not find service"), Loaded::default());
    }

    /// Shortened from what `diskutil info -plist` said on GitHub's Mac, with another name for the volume.
    #[test]
    fn sto_35_what_a_property_list_says_is_read() {
        let list = "<dict>
\t<key>VolumeName</key>
\t<string>&lt;key&gt;Internal&lt;/key&gt;&lt;true/&gt;</string>
\t<key>FileVault</key>
\t<true/>
\t<key>Internal</key>
\t<false/>
</dict>";
        assert_eq!(is_true(list, "FileVault"), Some(true));
        assert_eq!(is_true(list, "Internal"), Some(false));
        assert_eq!(is_true(list, "VolumeName"), None);
        assert_eq!(is_true(list, "Locked"), None);
    }

    /// What macOS 26.7.3 said about a user as whom nothing ran, and about one as whom a service did.
    #[test]
    fn gui_4_a_user_who_is_not_signed_in_is_known_whatever_runs_as_them() {
        let nothing = "Bad request.\nCould not find domain for user gui: 502\n";
        let service = "Could not print domain: 125: Domain does not support specified action\n";
        assert!(is_not_signed_in(Some(112), nothing));
        assert!(is_not_signed_in(Some(125), service));
        for (code, said) in [
            (
                Some(1),
                "Could not print domain: 1: Operation not permitted\n",
            ),
            (None, ""),
        ] {
            assert!(!is_not_signed_in(code, said), "{said}");
        }
    }

    /// The first is from macOS 26.7.3, the second from macOS 27.2.1.
    #[test]
    fn sto_32_gui_7_a_setting_that_was_never_set_is_known_on_each_macos() {
        let file = "/Library/Preferences/SystemConfiguration/autodiskmount";
        let key = "AutomountDisksWithoutUserLogin";
        for said in [
            format!("defaults[1:2] \nThe domain/default pair of ({file}, {key}) does not exist\n"),
            format!("Error: Domain '{file}' not found.\n"),
        ] {
            assert!(was_never_set(&said), "{said}");
        }
        for said in ["", "1\n", "Error: not allowed\n"] {
            assert!(!was_never_set(said), "{said}");
        }
    }

    #[test]
    fn run_30_a_property_list_holds_what_it_is_given_and_nothing_can_break_out_of_it() {
        let texts = [("A".to_owned(), "</string><key>UserName</key>&\r".to_owned())];
        let list = property_list(&[
            ("Label", Value::Text("tech.example".to_owned())),
            ("KeepAlive", Value::Yes),
            ("ExitTimeOut", Value::Number(30)),
            (
                "ProgramArguments",
                Value::List(vec!["/a b".to_owned(), String::new()]),
            ),
            ("EnvironmentVariables", Value::Texts(texts.into())),
        ]);
        let list = list.unwrap();
        let lines: Vec<_> = list.lines().skip(4).collect();
        let expected = [
            "<key>Label</key><string>tech.example</string>",
            "<key>KeepAlive</key><true/>",
            "<key>ExitTimeOut</key><integer>30</integer>",
            "<key>ProgramArguments</key><array><string>/a b</string><string></string></array>",
            "<key>EnvironmentVariables</key><dict><key>A</key><string>&lt;/string&gt;&lt;key&gt;\
             UserName&lt;/key&gt;&amp;&#13;</string></dict>",
            "</dict>",
            "</plist>",
        ];
        assert_eq!(lines, expected);
        for impossible in ["\0", "\u{1b}[31m", "\u{ffff}"] {
            let entry = [("Label", Value::Text(impossible.to_owned()))];
            assert!(property_list(&entry).is_err(), "{impossible:?}");
        }
    }
}
