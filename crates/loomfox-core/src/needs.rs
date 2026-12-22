//! What waits on you, read from the Loomfox folder alone: the approvals waiting for your
//! decision and the messages bots sent you, in each company and across all of them.
//!
//! The app's Needs you list adds what only it can see (a session's question, which takes the
//! session host's word on whether its program still runs, and failed Setup tabs); the parts
//! read from the folder are chosen here, so the app and `loomfox bridge` (the phone's link)
//! agree on them.

use std::path::{Path, PathBuf};

use crate::approval::{self, Approval};
use crate::mail::{self, Mail, Mailbox};
use crate::{Company, Loomfox};

/// The approvals of `approvals` waiting on you now, oldest (lowest number) first: those to
/// answer, and those whose answer stopped short ([`Approval::needs_you`]).
pub fn approvals_waiting(approvals: &[Approval], now: u64) -> Vec<&Approval> {
    let mut waiting: Vec<&Approval> = approvals.iter().filter(|item| item.needs_you(now)).collect();
    waiting.sort_by_key(|item| item.n);
    waiting
}

/// The messages of `mail` (your waiting box) that wait on you: all but a plain reply to a
/// question you asked on an approval, which shows on that approval instead.
pub fn mail_waiting<'a>(approvals: &[Approval], mail: &'a [Mail]) -> Vec<&'a Mail> {
    mail.iter().filter(|mail| !answers_question(approvals, mail)).collect()
}

/// Whether `mail` answers a question you asked on one of `approvals`.
pub fn answers_question(approvals: &[Approval], mail: &Mail) -> bool {
    matches!(approval::about_mail(approvals, mail), Some((_, Some(_))))
}

/// The approvals of the company at `company` as the screens show them: a command request as
/// its hook recorded it ([`approval::command::shown`]), never as the company folder says.
pub fn shown_approvals(company: &Path) -> Vec<Approval> {
    approval::list(company).into_iter().map(|item| approval::command::shown(company, item)).collect()
}

/// What waits on you in one company.
#[derive(Clone, Debug)]
pub struct Waiting {
    pub company: PathBuf,
    /// The company's name, as the rail shows it.
    pub name: String,
    pub approvals: Vec<Approval>,
    pub mail: Vec<Mail>,
    /// Bots their budget stops (Pause or Ask me first, at the limit): you raise it or allow more.
    pub budgets: Vec<crate::Fox>,
    /// Runs whose memory changes clash with another run's: you settle them.
    pub clashes: Vec<crate::dispatch::Run>,
}

impl Waiting {
    pub fn is_empty(&self) -> bool {
        self.approvals.is_empty() && self.mail.is_empty() && self.budgets.is_empty() && self.clashes.is_empty()
    }
}

/// What waits on you in `company`.
pub fn waiting(company: &Company, now: u64) -> Waiting {
    let approvals = shown_approvals(&company.path);
    let box_mail = mail::waiting(&company.path, &Mailbox::God);
    let mail = mail_waiting(&approvals, &box_mail).into_iter().cloned().collect();
    let approvals = approvals_waiting(&approvals, now).into_iter().cloned().collect();
    let budgets = company.foxes().into_iter().filter(|fox| !fox.pending && fox.budget.is_some_and(|budget| budget.stops())).collect();
    let clashes = crate::dispatch::conflicts(company);
    Waiting { company: company.path.clone(), name: company.name.clone(), approvals, mail, budgets, clashes }
}

/// What waits on you in every company of every globe under `root`, the companies in the
/// rail's order. Companies with nothing waiting are left out.
pub fn all(root: &Path, now: u64) -> Vec<Waiting> {
    let Ok(loomfox) = Loomfox::open(root) else { return Vec::new() };
    loomfox.globes().iter().flat_map(|globe| globe.companies()).map(|company| waiting(&company, now)).filter(|each| !each.is_empty()).collect()
}

/// What a company is known by outside the app: `{account}/{company id}`, never a path.
pub fn key_of(root: &Path, company: &Path) -> Option<String> {
    let loomfox = Loomfox::open(root).ok()?;
    loomfox.globes().into_iter().find_map(|globe| {
        let found = globe.companies().into_iter().find(|each| each.path == company)?;
        Some(format!("{}/{}", globe.account, found.id))
    })
}

/// The company `key` ([`key_of`]) names, if it is one of `root`'s: what a request from outside
/// the app names is looked up among the companies that exist, never opened as a folder it says.
pub fn company_by_key(root: &Path, key: &str) -> Option<Company> {
    let (account, id) = key.split_once('/')?;
    let loomfox = Loomfox::open(root).ok()?;
    let globe = loomfox.globes().into_iter().find(|globe| globe.account == account)?;
    globe.companies().into_iter().find(|company| company.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::{Kind, NewApproval, Status};

    fn company(root: &Path, globe: &str, id: &str) -> PathBuf {
        let path = root.join("globes").join(globe).join("companies").join(id);
        std::fs::create_dir_all(path.join("foxes/fern")).unwrap();
        std::fs::write(path.join("foxes/fern/fox.toml"), "name = \"Fern\"\nreports_to = \"GOD\"\n").unwrap();
        std::fs::write(path.join("company.toml"), format!("name = \"{id}\"\n")).unwrap();
        path
    }

    fn file(company: &Path, title: &str) -> Approval {
        approval::create(company, &NewApproval { kind: Kind::Publish, title: title.into(), requested_by: "fern".into(), ..Default::default() }).unwrap()
    }

    #[test]
    fn every_company_lists_what_waits_and_nothing_decided() {
        let tmp = tempfile::tempdir().unwrap();
        let a = company(tmp.path(), "me", "acme");
        let b = company(tmp.path(), "me", "beta");
        let _quiet = company(tmp.path(), "me", "quiet");
        let first = file(&a, "Publish the post");
        file(&a, "Publish the page");
        let decided = file(&b, "Ship it");
        approval::decide(&b, &decided, Status::Approved, None, None).unwrap();
        file(&b, "Ship it again");
        let all = all(tmp.path(), crate::time::now_secs());
        let names: Vec<(&str, Vec<&str>)> = all.iter().map(|each| (each.name.as_str(), each.approvals.iter().map(|item| item.title.as_str()).collect())).collect();
        assert_eq!(names, vec![("acme", vec!["Publish the post", "Publish the page"]), ("beta", vec!["Ship it again"])]);
        assert_eq!(all[0].approvals[0].n, first.n);
    }

    #[test]
    fn a_bot_at_its_budgets_stop_waits_on_you() {
        let tmp = tempfile::tempdir().unwrap();
        let a = company(tmp.path(), "me", "acme");
        let company = Company::open(&a).unwrap();
        assert!(waiting(&company, crate::time::now_secs()).is_empty());
        std::fs::write(a.join("foxes/fern/fox.toml"), "name = \"Fern\"\nreports_to = \"GOD\"\n[budget]\nmonthly_usd = 1.0\n").unwrap();
        let line = r#"{"fox":"fern","session":"s","model":"m","input":0,"output":0,"cache_write":0,"cache_read":0,"usd":2.5}"#;
        let file = crate::usage::month_file(&a, &crate::usage::this_month());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("{line}\n")).unwrap();
        let now = waiting(&company, crate::time::now_secs());
        assert_eq!(now.budgets.iter().map(|fox| fox.id.as_str()).collect::<Vec<_>>(), vec!["fern"]);
        assert!(!now.is_empty());
    }

    #[test]
    fn a_company_is_found_by_its_key_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let a = company(tmp.path(), "me", "acme");
        assert_eq!(key_of(tmp.path(), &a).as_deref(), Some("me/acme"));
        assert_eq!(company_by_key(tmp.path(), "me/acme").map(|company| company.path), Some(a));
        for bad in ["me/../me/acme", "me", "/me/acme", "me/acme/", "other/acme", "me/..", ""] {
            assert!(company_by_key(tmp.path(), bad).is_none(), "{bad}");
        }
    }
}
