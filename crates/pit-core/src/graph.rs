//! The project's branches as one picture: every repository of the project side by side, each
//! delivery with its cards' lanes joining its branch and the branch going into the stages, and
//! the branches no delivery made. What Lanes draws as its graph.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Serialize;

use crate::Repo;
use crate::delivery::{self, Sent};
use crate::lanes::{self, Lane, Status, Sync, YardOptions};

/// One branch in one repository, as the graph needs it.
#[derive(Debug, Clone, Serialize)]
pub struct At {
    /// Commits not in production.
    pub ahead: usize,
    /// In every stage before production.
    pub in_integration: bool,
    /// The stages before production it is in.
    pub stages: Vec<String>,
    pub in_production: bool,
    pub local: bool,
    /// On the remote.
    pub remote: bool,
    /// Commits on no remote branch at all.
    pub unpushed: usize,
    pub worktree: bool,
    /// Changed or untracked files in its worktree.
    pub dirty: usize,
    pub idle_days: u64,
    pub status: Status,
}

impl From<&Lane> for At {
    fn from(l: &Lane) -> Self {
        Self {
            ahead: l.ahead,
            in_integration: l.in_integration.is_some(),
            stages: l.in_stages.iter().map(|s| s.name.clone()).collect(),
            in_production: l.in_production.is_some(),
            local: l.local,
            remote: !matches!(l.sync, Sync::LocalOnly | Sync::Gone),
            unpushed: l.unpushed,
            worktree: l.worktree.is_some(),
            dirty: l.worktree.as_ref().map(|w| w.dirty).unwrap_or(0),
            idle_days: l.idle_days,
            status: l.status,
        }
    }
}

/// A branch across the project: where it is in each repository (`None`: not there).
#[derive(Debug, Clone, Serialize)]
pub struct Node {
    pub name: String,
    pub at: Vec<Option<At>>,
}

/// A card's lane inside a delivery.
#[derive(Debug, Clone, Serialize)]
pub struct CardLane {
    pub card: u32,
    pub title: String,
    pub node: Node,
    /// Repository by repository: all of the lane is in the delivery's branch there.
    pub joined: Vec<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeliveryNode {
    pub id: String,
    pub open: bool,
    pub created_at: u64,
    pub closed_at: Option<u64>,
    pub sent: Vec<Sent>,
    pub node: Node,
    pub lanes: Vec<CardLane>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Graph {
    pub production: String,
    /// Every stage before production, in order.
    pub stages: Vec<String>,
    /// The project's repositories, this one first.
    pub repos: Vec<String>,
    /// Open deliveries first, newest first, then the last concluded ones.
    pub deliveries: Vec<DeliveryNode>,
    /// Branches no delivery made, by name across the repositories.
    pub loose: Vec<Node>,
    /// Repositories that could not be read, and why.
    pub problems: Vec<String>,
}

/// Concluded deliveries the graph still shows.
const CLOSED_SHOWN: usize = 6;

/// The project's branches. `fetch` asks the remote first (slow; Lanes' refresh does it).
pub fn project(repo: &Repo, pitlane_home: &Path, fetch: bool) -> Result<Graph> {
    let repos = delivery::project(repo);
    let mut problems = Vec::new();
    let yards: Vec<HashMap<String, Lane>> = repos
        .iter()
        .map(|rr| match lanes::yard(rr, YardOptions { fetch, github: false }) {
            Ok(y) => y.lanes.into_iter().map(|l| (l.branch.clone(), l)).collect(),
            Err(e) => {
                problems.push(format!("{}: {e:#}", rr.name));
                HashMap::new()
            }
        })
        .collect();
    let node = |name: &str| Node { name: name.to_owned(), at: yards.iter().map(|y| y.get(name).map(At::from)).collect() };
    let has = |rr: &Repo, b: &str| rr.git.rev_parse(&format!("refs/heads/{b}")).ok().flatten().is_some();

    let mut all = delivery::of_repo(pitlane_home, &repo.root);
    all.sort_by_key(|d| (d.closed_at.is_some(), std::cmp::Reverse(d.closed_at.unwrap_or(d.created_at))));
    let mut claimed: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut closed = 0;
    for d in all {
        if d.closed_at.is_some() {
            closed += 1;
            if closed > CLOSED_SHOWN {
                continue;
            }
        }
        let branches = delivery::branches_of(repo, pitlane_home, &d.report).unwrap_or_else(|_| vec![d.branch.clone()]);
        let titles = delivery::card_titles(repo, pitlane_home, &d.report);
        let lanes = branches
            .iter()
            .skip(1)
            .map(|l| {
                let (card, title) = titles.iter().find(|(_, lane, _)| lane == l).map(|(c, _, t)| (*c, t.clone())).unwrap_or((0, String::new()));
                let joined = repos
                    .iter()
                    .map(|rr| has(rr, l) && has(rr, &d.branch) && rr.git.is_ancestor(&format!("refs/heads/{l}"), &format!("refs/heads/{}", d.branch)).unwrap_or(false))
                    .collect();
                CardLane { card, title, node: node(l), joined }
            })
            .collect();
        claimed.extend(branches);
        out.push(DeliveryNode { id: d.report.clone(), open: d.closed_at.is_none(), created_at: d.created_at, closed_at: d.closed_at, sent: d.sent.clone(), node: node(&d.branch), lanes });
    }
    // Everything else, oldest work last: the branches people still have to deal with.
    let mut names: Vec<String> = yards.iter().flat_map(|y| y.keys().cloned()).filter(|b| !claimed.contains(b)).collect();
    names.sort();
    names.dedup();
    let mut loose: Vec<Node> = names.iter().map(|n| node(n)).collect();
    loose.sort_by_key(|n| n.at.iter().flatten().map(|a| a.idle_days).min().unwrap_or(u64::MAX));
    Ok(Graph {
        production: repo.flow.flow.production.clone(),
        stages: repo.flow.flow.stages().map(str::to_owned).collect(),
        repos: repos.iter().map(|r| r.name.clone()).collect(),
        deliveries: out,
        loose,
        problems,
    })
}
