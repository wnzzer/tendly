use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Requirement,
    Ticket,
    Session,
    Report,
    Event,
    Condition,
    Evidence,
    Operation,
    Message,
    Approval,
    Person,
    System,
}

impl RefKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requirement => "requirement",
            Self::Ticket => "ticket",
            Self::Session => "session",
            Self::Report => "report",
            Self::Event => "event",
            Self::Condition => "condition",
            Self::Evidence => "evidence",
            Self::Operation => "operation",
            Self::Message => "message",
            Self::Approval => "approval",
            Self::Person => "person",
            Self::System => "system",
        }
    }
}

/// An object's identity, independent of its name, current state or workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Ref {
    pub kind: RefKind,
    pub id: String,
}

impl Ref {
    pub fn uuid(kind: RefKind, id: Uuid) -> Self {
        Self {
            kind,
            id: id.to_string(),
        }
    }

    pub fn report(id: i64) -> Self {
        Self {
            kind: RefKind::Report,
            id: id.to_string(),
        }
    }

    pub fn person() -> Self {
        Self {
            kind: RefKind::Person,
            id: "local".into(),
        }
    }

    pub fn system() -> Self {
        Self {
            kind: RefKind::System,
            id: "tendly".into(),
        }
    }

    pub fn uuid_id(&self) -> Option<Uuid> {
        Uuid::parse_str(&self.id).ok()
    }

    fn parse_id(kind: RefKind, id: &str) -> Result<Self, &'static str> {
        match kind {
            RefKind::Person if id == "local" => Ok(Self::person()),
            RefKind::System if id == "tendly" => Ok(Self::system()),
            RefKind::Person | RefKind::System => Err("unknown local actor"),
            RefKind::Report => id
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .map(Self::report)
                .ok_or("expected a positive report ID"),
            _ => Uuid::parse_str(id)
                .map(|id| Self::uuid(kind, id))
                .map_err(|_| "expected a UUID"),
        }
    }
}

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.kind.as_str(), self.id)
    }
}

impl std::str::FromStr for Ref {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (kind, id) = value.split_once(':').ok_or("expected kind:id")?;
        let kind = RefKind::deserialize(
            serde::de::value::StrDeserializer::<serde::de::value::Error>::new(kind),
        )
        .map_err(|_| "unknown reference kind")?;
        Self::parse_id(kind, id)
    }
}

impl<'de> Deserialize<'de> for Ref {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Input {
            Object { kind: RefKind, id: String },
            Canonical(String),
        }
        match Input::deserialize(deserializer)? {
            Input::Object { kind, id } => Self::parse_id(kind, &id),
            Input::Canonical(value) => value.parse(),
        }
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefEnvelope {
    pub target_ref: Ref,
    pub source_ref: Ref,
    #[serde(deserialize_with = "nullable_ref")]
    pub caused_by: Option<Ref>,
    #[serde(deserialize_with = "nullable_ref")]
    pub supersedes: Option<Ref>,
}

fn nullable_ref<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Ref>, D::Error> {
    Option::<Ref>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize)]
pub struct ObjectView {
    #[serde(rename = "ref")]
    pub reference: Ref,
    pub name: String,
    pub state: String,
    pub parent_ref: Option<Ref>,
    pub requirement_ref: Option<Ref>,
    pub ticket_ref: Option<Ref>,
    pub workspace_id: Option<Uuid>,
    pub tombstone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Ref>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<Ref>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<Ref>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutedEvent {
    pub event_id: Ref,
    pub kind: String,
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub refs: RefEnvelope,
    pub correlation_id: Option<Ref>,
    pub object_ref: Ref,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Ref>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub refs_derived: bool,
    pub payload: serde_json::Value,
}
