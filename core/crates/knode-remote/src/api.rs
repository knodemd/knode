//! The parameters and results of the `remote.*` methods. See `PROTOCOL.md` of the service.

use std::path::PathBuf;

use knode_format::Provenance;
use knode_service::SpaceGrant;
use serde::{Deserialize, Serialize};

/// `remote.status`: a [`Status`].
pub const STATUS: &str = "remote.status";
/// `remote.plan`: what Tailscale would do, a [`crate::tailscale::Plan`]. Changes nothing.
pub const PLAN: &str = "remote.plan";
/// `remote.turn_on`: [`TurnOn`] to [`Status`].
pub const TURN_ON: &str = "remote.turn_on";
/// `remote.turn_off`: to [`Status`].
pub const TURN_OFF: &str = "remote.turn_off";
/// `remote.requests`: the [`crate::door::Pending`] requests, newest first, without their codes.
pub const REQUESTS: &str = "remote.requests";
/// `remote.find`: the [`crate::door::Pending`] request that shows a code, from [`Find`]. An
/// error when none does.
pub const FIND: &str = "remote.find";
/// `remote.approve`: [`Approve`] to [`Connected`].
pub const APPROVE: &str = "remote.approve";
/// `remote.deny`: [`Deny`] to `{}`.
pub const DENY: &str = "remote.deny";
/// `remote.deny_all`: refuses every request that waits, to a [`Denied`].
pub const DENY_ALL: &str = "remote.deny_all";
/// `remote.connections`: a list of [`Connected`], newest first.
pub const CONNECTIONS: &str = "remote.connections";
/// `remote.revoke`: [`Revoke`] to `{}`.
pub const REVOKE: &str = "remote.revoke";

/// How remote access is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Whether it is on.
    pub enabled: bool,
    /// Whether the service listens now.
    pub listening: bool,
    /// The port on `127.0.0.1`.
    pub port: u16,
    /// The address to give an agent, when it was set up.
    pub address: Option<String>,
    /// Whether Knode set up Tailscale Funnel for it.
    pub tailscale: bool,
    /// What is wrong, for people.
    pub problem: Option<String>,
    /// How many requests wait for the person.
    pub waiting: usize,
}

/// Parameters of `remote.plan`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlanFor {
    /// The local port, or the one set now.
    #[serde(default)]
    pub port: Option<u16>,
}

/// Parameters of `remote.turn_on`. With nothing given, it is turned on as it was set up.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnOn {
    /// The local port.
    #[serde(default)]
    pub port: Option<u16>,
    /// The public address of a proxy or tunnel the person runs.
    #[serde(default)]
    pub public_url: Option<String>,
    /// Publish it with Tailscale Funnel at this address, the one `remote.plan` showed the
    /// person. Refused when it would be another one now.
    #[serde(default)]
    pub tailscale: Option<String>,
}

/// Parameters of `remote.find`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Find {
    /// The code the browser shows.
    pub code: String,
}

/// What an agent may do in a space.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Access {
    /// The space.
    pub space: PathBuf,
    /// `read` or `write`.
    pub level: String,
}

/// Parameters of `remote.approve`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approve {
    /// The code the browser shows.
    pub code: String,
    /// The spaces it may use: at least one.
    pub spaces: Vec<Access>,
    /// The person.
    pub by: Provenance,
}

/// Parameters of `remote.deny`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deny {
    /// The id of the request.
    pub request: String,
}

/// The result of `remote.deny_all`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Denied {
    /// How many requests were refused.
    pub denied: usize,
}

/// Parameters of `remote.revoke`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revoke {
    /// The id of the connection, or the name of its agent.
    pub connection: String,
    /// The person.
    pub by: Provenance,
}

/// An agent that is connected from elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connected {
    /// The id of the connection.
    pub id: String,
    /// The Knode agent it acts as: the author of its changes.
    pub agent: String,
    /// The name the program gives itself.
    pub name: String,
    /// The site that backs the name, if any.
    pub site: Option<String>,
    /// The host the browser went back to.
    pub returns_to: String,
    /// When it was approved, ms UTC.
    pub created_at: i64,
    /// When it last asked for something, ms UTC.
    pub last_used_at: Option<i64>,
    /// Whether it finished signing in.
    pub finished: bool,
    /// The spaces it was given a level in, with the level each has now.
    pub spaces: Vec<SpaceGrant>,
}
