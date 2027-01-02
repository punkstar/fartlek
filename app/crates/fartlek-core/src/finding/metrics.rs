//! Whether metrics are served where somebody wanted them (MET-5).

use super::{Finding, Report};

pub struct Facts {
    /// The address at which the daemon cannot listen, and why. It completes "because …".
    pub trouble: Option<(String, String)>,
}

pub fn judge(facts: Facts) -> Report {
    let mut report = Report::default();
    if let Some((listen, why)) = facts.trouble {
        report.findings.push(Finding {
            rule: "MET-5",
            about: vec![],
            what: format!("Metrics are on, and the daemon cannot serve them at {listen}."),
            why: format!("The reason is that {why}. Prometheus gets nothing from this machine."),
            next: "The daemon tries again every 30 seconds. If that does not help, choose another \
                   address with `fartlek metrics on --listen <address:port>`, or run `fartlek metrics off`."
                .to_owned(),
            command: None,
            accept: None,
        });
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn met_5_a_finding_names_the_address_and_the_reason() {
        assert_eq!(judge(Facts { trouble: None }), Report::default());
        let trouble = Some(("10.0.0.7:10062".to_owned(), "it is taken".to_owned()));
        let found = judge(Facts { trouble }).findings;
        let [finding] = &found[..] else {
            panic!("{found:?}")
        };
        assert!(finding.what.contains("10.0.0.7:10062"), "{finding:?}");
        assert!(finding.why.contains("it is taken"), "{finding:?}");
    }
}
