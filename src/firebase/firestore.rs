use crate::{
    backends,
    files::{self, Problem, Result, Source},
    mcp::required,
    projects::{FileEdit, Project, Projects},
};
use serde_json::{Value, json};
use std::path::Path;

const CONFIG: &str = "firebase.json";
const RULES: &str = "firestore.rules";
const INDEXES: &str = "firestore.indexes.json";
const SCHEMA: &str = "lib/freeflow_firestore_schema.dart";
const DEFAULT: &str = "(default)";

fn optional(projects: &Projects, project: &Project, path: &str) -> Result<Option<Source>> {
    match projects.file(project, path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.status.as_u16() == 404 => Ok(None),
        Err(error) => Err(error),
    }
}

struct Manifest {
    source: Option<Source>,
    data: Value,
}

fn database(entry: &Value) -> Result<&str> {
    let name = entry["database"].as_str().unwrap_or(DEFAULT);
    if name == DEFAULT || backends::firebase_project_id(name) {
        Ok(name)
    } else {
        Err(Problem::new(
            422,
            "Check the Firestore database ID in firebase.json.",
        ))
    }
}

impl Manifest {
    fn load(projects: &Projects, project: &Project) -> Result<Self> {
        let source = optional(projects, project, CONFIG)?;
        let data = if let Some(source) = &source {
            serde_json::from_str::<Value>(&source.content)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| Problem::new(422, "Fix the JSON object in firebase.json."))?
        } else {
            json!({})
        };
        Ok(Self { source, data })
    }

    fn entries(&self) -> Result<&[Value]> {
        match &self.data["firestore"] {
            Value::Null => Ok(&[]),
            entry @ Value::Object(_) => Ok(std::slice::from_ref(entry)),
            Value::Array(entries) if entries.iter().all(Value::is_object) => Ok(entries),
            _ => Err(Problem::new(
                422,
                "Use a Firestore configuration object or an array in firebase.json.",
            )),
        }
    }

    fn entry(&self, name: &str) -> Result<Option<usize>> {
        let mut found = None;
        for (index, entry) in self.entries()?.iter().enumerate() {
            if database(entry)? == name {
                if found.is_some() {
                    return Err(Problem::new(
                        422,
                        "Use one configuration per Firestore database.",
                    ));
                }
                found = Some(index);
            }
        }
        if found.is_none() && (name != DEFAULT || !self.entries()?.is_empty()) {
            return Err(Problem::new(404, "Choose a configured Firestore database."));
        }
        Ok(found)
    }
}

fn paths(entry: &Value) -> Result<(&str, &str)> {
    let rules = entry["rules"].as_str().unwrap_or(RULES);
    let indexes = entry["indexes"].as_str().unwrap_or(INDEXES);
    files::relative_parts(rules)?;
    files::relative_parts(indexes)?;
    if rules.eq_ignore_ascii_case(indexes)
        || [rules, indexes]
            .iter()
            .any(|path| path.eq_ignore_ascii_case(CONFIG) || path.eq_ignore_ascii_case(SCHEMA))
    {
        return Err(Problem::new(
            422,
            "Choose distinct files for Firestore rules and indexes.",
        ));
    }
    Ok((rules, indexes))
}

fn describe(projects: &Projects, project: &Project, entry: &Value) -> Result<Value> {
    let (rules, indexes) = paths(entry)?;
    Ok(
        json!({"database":database(entry)?,"rules":rules,"indexes":indexes,
        "rulesExists":optional(projects, project, rules)?.is_some(),
        "indexesExist":optional(projects, project, indexes)?.is_some()}),
    )
}

pub(super) fn layouts(projects: &Projects, project: &Project) -> Result<Vec<Value>> {
    let manifest = Manifest::load(projects, project)?;
    let entries = manifest.entries()?;
    if entries.is_empty() {
        return Ok(vec![describe(projects, project, &Value::Null)?]);
    }
    entries
        .iter()
        .map(|entry| describe(projects, project, entry))
        .collect()
}

fn starter_rules(collection: &str) -> String {
    format!(
        r#"rules_version = '2';
service cloud.firestore {{
  match /databases/{{database}}/documents {{
    match /{collection}/{{document}} {{
      function ownsExisting() {{
        return request.auth != null && resource.data.ownerId == request.auth.uid;
      }}

      function ownsIncoming() {{
        return request.auth != null && request.resource.data.ownerId == request.auth.uid;
      }}

      allow read, delete: if ownsExisting();
      allow create: if ownsIncoming();
      allow update: if ownsExisting() && ownsIncoming();
    }}
  }}
}}
"#
    )
}

fn pretty(value: &Value) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(value)?))
}

pub(super) fn prepare(projects: &Projects, project: &Project, input: &Value) -> Result<Value> {
    let collection = required(input, "collection")?.trim();
    if collection.len() > 60
        || !collection.starts_with(|c: char| c.is_ascii_lowercase())
        || !collection
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(Problem::new(
            400,
            "Enter a collection name starting with a lowercase letter and containing letters, numbers, hyphens or underscores.",
        ));
    }
    let database = required(input, "database")?;
    let mut manifest = Manifest::load(projects, project)?;
    let index = manifest.entry(database)?;
    let current = index
        .map(|index| manifest.entries().expect("validated entries")[index].clone())
        .unwrap_or_else(|| json!({}));
    let (rules, indexes) = paths(&current)?;
    let mut configured = current.clone();
    configured["rules"] = json!(rules);
    configured["indexes"] = json!(indexes);
    let mut edits = Vec::new();
    if configured != current {
        if let (Some(index), Some(entries)) = (index, manifest.data["firestore"].as_array_mut()) {
            entries[index] = configured;
        } else {
            manifest.data["firestore"] = configured;
        }
        edits.push(FileEdit {
            path: CONFIG.into(),
            revision: manifest.source.and_then(|source| source.revision),
            content: Some(pretty(&manifest.data)?),
        });
    }
    let schema = format!(
        "abstract final class FreeflowFirestoreSchema {{\n  static const collection = '{collection}';\n  static const ownerId = 'ownerId';\n  static const updatedAt = 'updatedAt';\n}}\n"
    );
    let index_config = pretty(
        &json!({"indexes":[{"collectionGroup":collection,"queryScope":"COLLECTION",
        "fields":[{"fieldPath":"ownerId","order":"ASCENDING"},{"fieldPath":"updatedAt","order":"DESCENDING"}]}],
        "fieldOverrides":[]}),
    )?;
    for (path, content) in [
        (rules, starter_rules(collection)),
        (indexes, index_config),
        (SCHEMA, schema),
    ] {
        if optional(projects, project, path)?.is_none() {
            edits.push(FileEdit {
                path: path.into(),
                revision: None,
                content: Some(content),
            });
        }
    }
    let created = edits
        .iter()
        .map(|edit| edit.path.as_str())
        .collect::<Vec<_>>();
    projects.apply_edits(project, &edits)?;
    Ok(json!({"prepared":created}))
}

pub(super) struct Deployment {
    pub project_id: String,
    pub database: String,
    sources: [Source; 2],
    pub review: String,
}

impl Deployment {
    pub(super) fn load(projects: &Projects, project: &Project, database: &str) -> Result<Self> {
        let firebase = &backends::state(projects, project)?["firebase"];
        let project_id = firebase["projectId"].as_str().unwrap_or_default();
        if !backends::firebase_project_id(project_id)
            || firebase["authEmulatorPort"]
                .as_str()
                .is_some_and(|port| !port.is_empty())
        {
            return Err(Problem::new(
                422,
                "Connect the Firebase cloud app you want to deploy to.",
            ));
        }
        let manifest = Manifest::load(projects, project)?;
        let index = manifest.entry(database)?;
        let entry = index
            .map(|index| &manifest.entries().expect("validated entries")[index])
            .unwrap_or(&Value::Null);
        let (rules, indexes) = paths(entry)?;
        let sources = [
            projects.file(project, rules)?,
            projects.file(project, indexes)?,
        ];
        if sources[0].content.trim().is_empty() {
            return Err(Problem::new(
                422,
                "Save Firestore security rules before reviewing deployment.",
            ));
        }
        let indexes = serde_json::from_str::<Value>(&sources[1].content).ok();
        if !indexes.is_some_and(|value| {
            value["indexes"].is_array()
                && (value["fieldOverrides"].is_null() || value["fieldOverrides"].is_array())
        }) {
            return Err(Problem::new(
                422,
                "Check the Firestore index JSON. Use an indexes array and, if present, a fieldOverrides array.",
            ));
        }
        let review = files::revision(serde_json::to_vec(&json!([
            project_id, database, &sources
        ]))?);
        Ok(Self {
            project_id: project_id.into(),
            database: database.into(),
            sources,
            review,
        })
    }

    pub(super) fn preview(&self) -> Value {
        json!({"projectId":self.project_id,"database":self.database,"review":self.review,"files":self.sources})
    }

    pub(super) fn stage(&self, root: &Path) -> Result<()> {
        let [rules, indexes] = &self.sources;
        files::atomic_write(&root.join(RULES), &rules.content, 0o600)?;
        files::atomic_write(&root.join(INDEXES), &indexes.content, 0o600)?;
        files::write_json(
            &root.join(CONFIG),
            &json!({"firestore":{
                "database":self.database, "rules":RULES,"indexes":INDEXES
            }}),
        )
    }
}
