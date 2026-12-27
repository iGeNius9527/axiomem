//! A bounded, provenance-first archive. It can find *inactive* statements.
//! Never merge archive excerpts into the active search context.

use axiomem_ontology::sha256_hex_bytes;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

use crate::schema::{required_fields, DEFAULT_TEXT_LIMIT};
use crate::{
    check_id, check_text, classify_operation, require, AxiomemError, Event, TeamStore, World,
};

/// Archive selectors intersect. Without a target, at least one structured
/// filter is required. Pagination uses exclusive event sequence numbers.
#[derive(Clone, Copy, Debug)]
pub struct AuditOptions<'a> {
    pub task: Option<&'a str>,
    pub author: Option<&'a str>,
    /// A human and all delegated accounts. Only available in team stores.
    pub principal: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub at: Option<usize>,
    pub known: Option<usize>,
    pub after: usize,
    pub limit: usize,
}

impl Default for AuditOptions<'_> {
    fn default() -> Self {
        Self {
            task: None,
            author: None,
            principal: None,
            operation: None,
            at: None,
            known: None,
            after: 0,
            limit: 30,
        }
    }
}

enum Selector<'a> {
    Filter,
    Id(&'a str),
    Seq(usize),
    Related(&'a str),
    Fact(&'a str, Option<Value>),
    Text(String),
}

impl<'a> Selector<'a> {
    fn parse(target: Option<&'a str>, options: &AuditOptions<'_>) -> Result<Self, AxiomemError> {
        require(
            (1..=100).contains(&options.limit),
            "audit limit must be between 1 and 100",
        )?;
        if let Some(task) = options.task {
            check_id(task)?;
        }
        if let Some(author) = options.author {
            check_id(author)?;
        }
        if let Some(person) = options.principal {
            check_id(person)?;
        }
        if let Some(op) = options.operation {
            require(required_fields(op).is_some(), "unknown audit operation")?;
        }
        let Some(target) = target else {
            require(
                options.task.is_some()
                    || options.author.is_some()
                    || options.principal.is_some()
                    || options.operation.is_some(),
                "audit requires a target or a task, author, principal or operation filter",
            )?;
            return Ok(Self::Filter);
        };
        let query = check_text(target, DEFAULT_TEXT_LIMIT)?.trim();
        if let Some(id) = query.strip_prefix("id:") {
            return Ok(Self::Id(check_id(id)?));
        }
        if let Some(id) = query.strip_prefix("related:") {
            return Ok(Self::Related(check_id(id)?));
        }
        if let Some(target) = query.strip_prefix("fact:") {
            let Some((field, raw)) = target.split_once('=') else {
                return Ok(Self::Fact(check_id(target)?, None));
            };
            let value = serde_json::from_str::<Value>(raw)
                .ok()
                .filter(|v| {
                    v.is_i64()
                        || v.is_boolean()
                        || v.as_str().is_some_and(|s| check_text(s, 256).is_ok())
                })
                .ok_or_else(|| {
                    AxiomemError::Rejected(
                        "fact value must be a JSON integer, boolean or quoted non-empty text"
                            .into(),
                    )
                })?;
            return Ok(Self::Fact(check_id(field)?, Some(value)));
        }
        if let Some(seq) = query.strip_prefix("[#") {
            let seq = seq
                .strip_suffix(']')
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n > 0 && query == format!("[#{n}]"))
                .ok_or_else(|| {
                    AxiomemError::Rejected("expected an exact event mark such as [#17]".into())
                })?;
            return Ok(Self::Seq(seq));
        }
        Ok(Self::Text(query.to_lowercase()))
    }
}

/// Typed event-to-event relations, always from the newer event to the
/// earlier event. Task requirements are deliberately distinct from Uses.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Relation {
    Supersedes,
    Uses,
    ConsumesAdoption,
    ReliesOn,
    Adopts,
    Offers,
    Accepts,
    Cancels,
    Reviews,
    Withdraws,
    Attests,
    Replaces,
    Cites,
    Revokes,
    Retires,
    Reopens,
}

#[derive(Clone, Copy, Debug)]
struct Link {
    relation: Relation,
    from: usize,
    to: usize,
}

impl Link {
    fn other(&self, seq: usize) -> usize {
        if self.from == seq {
            self.to
        } else {
            self.from
        }
    }
}

/// Sequence postings and one-hop adjacency, built once per verified world.
/// No event payload copies, external index files or independent writes.
#[derive(Default)]
pub(crate) struct ArchiveIndex {
    ids: HashMap<String, usize>,
    by_task: BTreeMap<String, Vec<usize>>,
    by_author: BTreeMap<String, Vec<usize>>,
    by_principal: BTreeMap<String, Vec<usize>>,
    by_operation: BTreeMap<String, Vec<usize>>,
    by_field: BTreeMap<String, Vec<usize>>,
    links: HashMap<usize, Vec<Link>>,
}

pub(crate) fn tasks_of(event: &Event) -> Vec<&str> {
    if event.op == "plan" {
        return event.data["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|spec| spec.get("id")?.as_str())
            .collect();
    }
    ["task", "source_task"]
        .iter()
        .filter_map(|key| event.data.get(*key)?.as_str())
        .collect()
}

// Do not treat prose, a copy, or a summary as a structured claim. One
// downstream event can report a field from several distinct inputs.
fn measurements(event: &Event) -> impl Iterator<Item = (&str, &str, &Value)> {
    let primary = event
        .data
        .get("artifact")
        .and_then(Value::as_str)
        .zip(event.data.get("facts"))
        .into_iter();
    let reports = event
        .data
        .get("claims")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(id, fields)| (id.as_str(), fields));
    primary.chain(reports).flat_map(|(source, values)| {
        values
            .as_object()
            .into_iter()
            .flatten()
            .map(move |(key, value)| (source, key.as_str(), value))
    })
}

impl ArchiveIndex {
    fn add(&mut self, from: usize, relation: Relation, to: Option<&str>) {
        if let Some(&to) = to.and_then(|id| self.ids.get(id)) {
            let link = Link { from, to, relation };
            self.links.entry(from).or_default().push(link);
            self.links.entry(to).or_default().push(link);
        }
    }

    fn build(world: &World) -> Self {
        use Relation::*;
        let mut index = Self::default();
        let mut owners = HashMap::new();
        let mut focus = HashMap::new();
        let mut offers = HashMap::new();
        for e in &world.history {
            let seq = e.seq;
            let id = e.id.as_str();
            for task in tasks_of(e) {
                index.by_task.entry(task.to_string()).or_default().push(seq);
            }
            index
                .by_author
                .entry(e.actor.clone())
                .or_default()
                .push(seq);
            if let Some(person) = world.principal(&e.actor) {
                index
                    .by_principal
                    .entry(person.to_string())
                    .or_default()
                    .push(seq);
            }
            index
                .by_operation
                .entry(e.op.clone())
                .or_default()
                .push(seq);
            for (_, key, _) in measurements(e) {
                let list = index.by_field.entry(key.to_string()).or_default();
                if list.last() != Some(&seq) {
                    list.push(seq);
                }
            }
            let val = |key: &str| e.data.get(key).and_then(Value::as_str);
            let task = val("task").unwrap_or("");
            match e.op.as_str() {
                "assign" | "accept" | "takeover" => {
                    index.add(seq, Supersedes, owners.insert(task, id));
                    if e.op == "accept" {
                        index.add(seq, Accepts, val("offer"));
                    } else {
                        index.add(seq, Cancels, offers.get(task).copied());
                    }
                    offers.remove(task);
                }
                "offer" => {
                    offers.insert(task, id);
                    index.add(seq, Offers, val("checkpoint"));
                }
                "cancel" => {
                    offers.remove(task);
                    index.add(seq, Cancels, val("offer"));
                }
                "checkpoint" | "submit" => {
                    index.add(seq, Supersedes, focus.insert(task, id));
                    if let Some(inputs) = e.data["inputs"].as_object() {
                        for input in inputs.values() {
                            index.add(seq, Uses, input.as_str());
                        }
                    }
                    if let Some(basis) = e.data.get("basis").and_then(Value::as_object) {
                        for witnesses in basis.values() {
                            for id in witnesses.as_array().into_iter().flatten() {
                                index.add(seq, ReliesOn, id.as_str());
                            }
                        }
                    }
                    if let Some(adoptions) = e.data["adoptions"].as_array() {
                        for finding in adoptions {
                            index.add(seq, ConsumesAdoption, finding.as_str());
                        }
                    }
                }
                "reopen" => index.add(seq, Reopens, focus.remove(task)),
                "review" => index.add(seq, Reviews, val("artifact")),
                "withdraw" => index.add(seq, Withdraws, val("review")),
                "attest" => {
                    index.add(seq, Attests, val("artifact"));
                    index.add(seq, Replaces, val("replaces"));
                }
                "cite" => index.add(seq, Cites, val("source")),
                "adopt" => index.add(seq, Adopts, val("finding")),
                "revoke" => index.add(seq, Revokes, val("evidence")),
                _ => {}
            }
            index.ids.insert(e.id.clone(), seq);
        }
        // Late invalidators may be named, but never materialize a future
        // event, its positive assertions, or its text in the archive.
        for (old, change) in &world.evidence.voided {
            if let Some(&seq) = index.ids.get(change) {
                if world.history[seq - 1].op == "retire" {
                    index.add(seq, Retires, Some(old));
                }
            }
        }
        for (&seq, links) in &mut index.links {
            links.sort_by_key(|other| other.other(seq));
        }
        index
    }

    fn candidates<'a>(
        &'a self,
        selector: &Selector<'_>,
        options: &AuditOptions<'_>,
        end: usize,
    ) -> Box<dyn Iterator<Item = usize> + 'a> {
        let after = options.after;
        let postings = |numbers: Option<&'a Vec<usize>>| {
            let list = numbers.map(Vec::as_slice).unwrap_or_default();
            list[list.partition_point(|&n| n <= after)..]
                .iter()
                .copied()
        };
        match selector {
            Selector::Seq(n) => Box::new(std::iter::once(*n)),
            Selector::Id(id) => Box::new(self.ids.get(*id).copied().into_iter()),
            Selector::Related(id) => {
                let seq = self.ids.get(*id).copied().unwrap_or(0);
                let links = self.links.get(&seq).map(Vec::as_slice).unwrap_or_default();
                let start = links.partition_point(|link| link.other(seq) <= after);
                let mut previous = 0;
                Box::new(
                    links[start..]
                        .iter()
                        .map(move |link| link.other(seq))
                        .filter(move |&n| {
                            let unique = n != previous;
                            previous = n;
                            unique
                        }),
                )
            }
            _ => {
                // Scan the shortest posting list, then intersect remaining filters.
                let shortest = [
                    match selector {
                        Selector::Fact(key, _) => Some(self.by_field.get(*key)),
                        _ => None,
                    },
                    options.task.map(|v| self.by_task.get(v)),
                    options.author.map(|v| self.by_author.get(v)),
                    options.principal.map(|v| self.by_principal.get(v)),
                    options.operation.map(|v| self.by_operation.get(v)),
                ]
                .into_iter()
                .flatten()
                .min_by_key(|list| list.map_or(0, Vec::len));
                match shortest {
                    Some(list) => Box::new(postings(list)),
                    None => Box::new(after.saturating_add(1)..=end),
                }
            }
        }
    }
}

const EXCERPT_CHARS: usize = 192;
const MAX_LINKS: usize = 16;

fn excerpt(field: &str, text: &str, query: Option<&str>) -> Option<Value> {
    // Count original characters, including when Unicode lowercasing expands
    // one character to several. Keep the start of a match in the excerpt.
    let offset = if let Some(query) = query {
        let pos = text.to_lowercase().find(query)?;
        let mut bytes = 0;
        text.chars()
            .take_while(|ch| {
                bytes += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                bytes <= pos
            })
            .count()
    } else {
        0
    };
    let start = offset.saturating_sub(EXCERPT_CHARS / 4);
    let mut chars = text.chars().skip(start);
    let snippet: String = chars.by_ref().take(EXCERPT_CHARS).collect();
    Some(json!({"field":field,"text":snippet,"start":start,
        "truncated": start!=0 || chars.next().is_some()}))
}

fn match_excerpt(e: &Event, task: Option<&str>, query: Option<&str>) -> Option<Value> {
    if let Some(specs) = e.data.get("tasks").and_then(Value::as_array) {
        for spec in specs {
            if task.is_some() && spec["id"].as_str() != task {
                continue;
            }
            for key in ["goal", "criteria", "id"] {
                if let Some(mut hit) = spec[key].as_str().and_then(|s| excerpt(key, s, query)) {
                    hit["task"] = spec["id"].clone();
                    return Some(hit);
                }
            }
        }
    }
    // Include typed fields in literal searches without putting a source's
    // untrusted prose in a current decision.
    if let Some(query) = query {
        for key in ["facts", "claims"] {
            if let Some(values) = e.data.get(key) {
                if let Some(hit) = excerpt(key, &values.to_string(), Some(query)) {
                    return Some(hit);
                }
            }
        }
    }
    for key in [
        "content",
        "summary",
        "progress",
        "next_step",
        "reason",
        "note",
        "purpose",
        "evidence",
        "result",
        "verdict",
        "slot",
        "root",
        "to",
        "task",
        "source_task",
    ] {
        if let Some(hit) = e
            .data
            .get(key)
            .and_then(Value::as_str)
            .and_then(|s| excerpt(key, s, query))
        {
            return Some(hit);
        }
    }
    for (key, text) in [("id", &e.id), ("actor", &e.actor), ("op", &e.op)] {
        if let Some(hit) = excerpt(key, text, query) {
            return Some(hit);
        }
    }
    None
}

impl World {
    // An approved artifact may have withdrawn measurements and copies in
    // its history. Its own usability never vouches for those individual rows.
    fn usable_as_support(&self, event: &Event) -> bool {
        event.op == "attest"
            && matches!(event.data["result"].as_str(), Some("support" | "pass"))
            && !self.evidence.voided.contains_key(&event.id)
            && self
                .record_of(event)
                .is_some_and(|id| self.is_usable_record(id))
    }

    // Grounding is evaluated at (at, known), even when the value still
    // happens to be the same after a primary source was replaced.
    fn fact_matches(&self, event: &Event, field: &str, expected: Option<&Value>) -> Option<Value> {
        let mut items = Vec::new();
        let mut omitted = 0;
        for (source, name, value) in measurements(event) {
            if name != field || expected.is_some_and(|v| v != value) {
                continue;
            }
            if items.len() == MAX_LINKS {
                omitted += 1;
                continue;
            }
            let grounded = if event.op == "attest" {
                self.usable_as_support(event)
            } else {
                self.model.has(&[
                    "supportedClaim",
                    &event.id,
                    source,
                    field,
                    &value.to_string(),
                ])
            };
            items.push(json!({"source":source, "value":value, "grounded":grounded}));
        }
        let first = items.first()?;
        let kind = if event.op == "attest" {
            "facts"
        } else {
            "claims"
        };
        let mut hit = excerpt(kind, &first["value"].to_string(), None)?;
        hit["field_name"] = json!(field);
        hit["matches"] = Value::Array(items);
        hit["matches_omitted"] = json!(omitted);
        Some(hit)
    }

    fn audit_entry(
        &self,
        index: &ArchiveIndex,
        event: &Event,
        hash: &str,
        excerpt: Value,
        related: Option<usize>,
    ) -> Value {
        let status = self.event_status(event);
        let links = index
            .links
            .get(&event.seq)
            .map(Vec::as_slice)
            .unwrap_or_default();
        // A busy primary can have thousands of links. A related: lookup
        // must still show the edge that led to it even outside the first 16.
        let selected = related.map_or(&[][..], |target| {
            let start = links.partition_point(|edge| edge.other(event.seq) < target);
            let end = links.partition_point(|edge| edge.other(event.seq) <= target);
            &links[start..end]
        });
        let edges: Vec<_> = selected
            .iter()
            .chain(links.iter().filter(|e| Some(e.other(event.seq)) != related))
            .take(MAX_LINKS)
            .map(|edge| {
                json!({
                    "from":self.history[edge.from-1].id, "relation":edge.relation,
                    "to":self.history[edge.to-1].id,
                })
            })
            .collect();
        let mut result = json!({
            "seq":event.seq,"id":event.id,"time":event.time,"author":event.actor,
            "role":self.roster.get(&event.actor),"operation":event.op,"category":classify_operation(&event.op,&event.data),
            "tasks":tasks_of(event),"status":status,"event_hash":hash,
            "excerpt":excerpt,"links":edges,"links_omitted":links.len().saturating_sub(MAX_LINKS),
        });
        if let Some(identity) = self.identity(&event.actor) {
            result["identity"] = identity;
        }
        for key in ["slot", "result", "verdict", "root", "to", "facts"] {
            if let Some(value) = event.data.get(key) {
                result[key] = value.clone();
            }
        }
        if let Some(record) = self.record_of(event) {
            if let Some(item) = self.records.get(record) {
                let task = item.data["task"].as_str().unwrap_or("");
                result["record"] = json!({"id":record, "task":task,"state":self.state(task),
                    "current":self.focus.get(task).map(String::as_str)==Some(record),
                    "stale":self.model.has(&["stale",record]),
                    "usable":self.is_usable_record(record),
                    "sha256":sha256_hex_bytes(item.data["content"].as_str().unwrap_or_default().as_bytes())});
                let lost = self.model.values("lostWitness", record);
                if !lost.is_empty() {
                    result["record"]["lost_witnesses"] = json!(lost);
                }
                if let Some(change) = self.evidence.changes.get(record) {
                    result["record"]["basis_change"] = json!(change.id);
                }
            }
        }
        match event.op.as_str() {
            "review" => {
                if let Some(id) = self.removed.get(&event.id) {
                    result["withdrawn_by"] = json!(id);
                }
                if self.evidence.obsolete_vote(event) {
                    result["obsolete_by"] = result["record"]["basis_change"].clone();
                }
            }
            "attest" | "cite" => {
                let original = self.evidence.original_id(&event.id);
                result["original"] = json!(original);
                result["usable_as_support"] = json!(self.usable_as_support(event));
                if let Some(root) = self.evidence.source_root(original) {
                    result["root"] = json!(root);
                }
                if let Some(id) = self.evidence.voided.get(original) {
                    result["voided_by"] = json!(id);
                }
            }
            _ => {}
        }
        result
    }
}

impl TeamStore {
    /// Locate history, including retracted evidence, with verified provenance.
    /// This endpoint never changes the active-context filters or grants authority.
    pub fn audit(
        &self,
        target: Option<&str>,
        options: AuditOptions<'_>,
    ) -> Result<Value, AxiomemError> {
        let selector = Selector::parse(target, &options)?;
        let log = self.verified_log()?;
        let (t, k) = log.horizons(options.at, options.known)?;
        let world = log.project(self.config(), t, k)?;
        if let Some(author) = options.author {
            require(world.roster.contains_key(author), "unknown audit author")?;
        }
        if let Some(person) = options.principal {
            require(
                world.principal(person) == Some(person),
                "principal must name a human in a format 3 team store",
            )?;
        }
        let index = world.archive.get_or_init(|| ArchiveIndex::build(&world));
        let related = match &selector {
            Selector::Related(id) => index.ids.get(*id).copied(),
            _ => None,
        };
        let query = if let Selector::Text(text) = &selector {
            Some(text.as_str())
        } else {
            None
        };
        let mut hits = Vec::new();
        let mut next_after = None;
        let mut last = options.after;
        for seq in index.candidates(&selector, &options, t) {
            if seq <= options.after || seq > t {
                continue;
            }
            let event = &world.history[seq - 1];
            if options.author.is_some_and(|author| author != event.actor)
                || options
                    .principal
                    .is_some_and(|person| world.principal(&event.actor) != Some(person))
                || options.operation.is_some_and(|op| op != event.op)
                || options
                    .task
                    .is_some_and(|task| !tasks_of(event).contains(&task))
            {
                continue;
            }
            let hit = match &selector {
                Selector::Fact(field, value) => world.fact_matches(event, field, value.as_ref()),
                _ => match_excerpt(event, options.task, query),
            };
            let Some(hit) = hit else {
                continue;
            };
            if hits.len() == options.limit {
                next_after = Some(last);
                break;
            }
            hits.push(world.audit_entry(index, event, &log.hashes[seq], hit, related));
            last = seq;
        }
        Ok(json!({
            "actor":self.actor(),"head":log.events.len(),"at":t,"known":k,
            "data":{"archive":true,"integrity_verified":true,
                "at_hash":log.hashes[t],"known_hash":log.hashes[k],
                "events":hits,"next_after":next_after}
        }))
    }
}
