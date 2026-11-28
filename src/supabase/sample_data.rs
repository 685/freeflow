use super::*;
use uuid::Uuid;

const TABLES: &str = "
    select c.relname as name
    from pg_catalog.pg_class c
    join pg_catalog.pg_namespace n on n.oid = c.relnamespace
    where n.nspname = 'public' and c.relkind in ('r', 'p')
    order by c.relname
";

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn literal(value: &str) -> String {
    format!("E'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
}

fn column_query(table: &str) -> String {
    format!(
        "select a.attname as name, t.typname as type,
            a.attnotnull as required,
            (a.atthasdef or a.attidentity <> '' or a.attgenerated <> '') as automatic,
            case when t.typname in ('varchar', 'bpchar') and a.atttypmod >= 4
                then a.atttypmod - 4 end as max_length,
            exists (select 1 from pg_catalog.pg_constraint fk where fk.conrelid = c.oid
                and fk.contype = 'f' and a.attnum = any(fk.conkey)) as foreign_key,
            exists (select 1 from pg_catalog.pg_constraint fk where fk.conrelid = c.oid
                and fk.contype = 'f' and fk.conkey = array[a.attnum]
                and fk.confrelid = pg_catalog.to_regclass('auth.users')) as auth_user,
            (select e.enumlabel from pg_catalog.pg_enum e where e.enumtypid = t.oid
                order by e.enumsortorder limit 1) as enum_value
        from pg_catalog.pg_class c
        join pg_catalog.pg_namespace n on n.oid = c.relnamespace
        join pg_catalog.pg_attribute a on a.attrelid = c.oid
        join pg_catalog.pg_type t on t.oid = a.atttypid
        where n.nspname = 'public' and c.relkind in ('r', 'p') and c.relname = {}
            and a.attnum > 0 and not a.attisdropped
        order by a.attnum",
        literal(table)
    )
}

enum Field {
    Text(usize),
    Number,
    Boolean,
    Expression(&'static str),
    Uuid,
    Fixed(String),
}

impl Field {
    fn for_column(column: &Value, user: Option<Uuid>) -> Option<Self> {
        if column["auth_user"] == true
            && let Some(user) = user
        {
            return Some(Self::Fixed(literal(&user.to_string())));
        }
        if column["automatic"] == true || column["foreign_key"] == true {
            return None;
        }
        let value = match column["type"].as_str()? {
            "text" | "varchar" | "bpchar" | "citext" => {
                Self::Text(column["max_length"].as_u64().unwrap_or(60).min(60) as usize)
            }
            "int2" | "int4" | "int8" | "float4" | "float8" | "numeric" => Self::Number,
            "bool" => Self::Boolean,
            "date" => Self::Expression("current_date"),
            "timestamp" | "timestamptz" => Self::Expression("now()"),
            "time" | "timetz" => Self::Expression("current_time"),
            "json" | "jsonb" => Self::Expression("'{}'"),
            "uuid" => Self::Uuid,
            _ => Self::Fixed(literal(column["enum_value"].as_str()?)),
        };
        Some(value)
    }

    fn sql(&self, batch: &str, row: u64, column: &str) -> String {
        match self {
            Self::Text(limit) => literal(
                &format!("{row} Sample {}", &batch[..10])
                    .chars()
                    .take(*limit)
                    .collect::<String>(),
            ),
            Self::Number => row.to_string(),
            Self::Boolean => (row % 2 == 1).to_string(),
            Self::Expression(expression) => expression.to_string(),
            Self::Uuid => {
                let revision = files::revision(format!("{batch}:{row}:{column}"));
                let uuid = Uuid::parse_str(&revision[..32]).expect("hex revision is a valid UUID");
                literal(&uuid.to_string())
            }
            Self::Fixed(value) => value.clone(),
        }
    }
}

fn plan(
    table: &str,
    columns: &[Value],
    user: Option<Uuid>,
    count: u64,
    batch: Uuid,
) -> Result<String> {
    if columns.is_empty() {
        return Err(Problem::new(
            404,
            "Choose a table with columns in the public schema.",
        ));
    }
    if user.is_some() && !columns.iter().any(|column| column["auth_user"] == true) {
        return Err(Problem::new(
            422,
            "This table has no direct foreign key to auth.users. Choose a table that stores the account ID, or leave the email blank.",
        ));
    }
    let mut fields = Vec::new();
    for column in columns {
        let name = required(column, "name")?;
        if let Some(field) = Field::for_column(column, user) {
            fields.push((name, field));
        } else if column["required"] == true && column["automatic"] != true {
            let hint = if column["auth_user"] == true {
                "Enter the email of an existing test account."
            } else {
                "Use a SQL migration to provide values for this column."
            };
            return Err(Problem::new(
                422,
                format!("The required column {name} needs a value. {hint}"),
            ));
        }
    }
    if fields.is_empty() {
        fields.push((required(&columns[0], "name")?, Field::Expression("default")));
    }
    let names = fields
        .iter()
        .map(|(name, _)| identifier(name))
        .collect::<Vec<_>>()
        .join(", ");
    let tag = batch.simple().to_string();
    let values = (1..=count)
        .map(|row| {
            let values = fields
                .iter()
                .map(|(name, field)| field.sql(&tag, row, name))
                .collect::<Vec<_>>()
                .join(", ");
            format!("    ({values})")
        })
        .collect::<Vec<_>>()
        .join(",\n");
    let table = identifier(table);
    Ok(format!(
        "with added as (\n  insert into public.{table} ({names}) values\n{values}\n  returning 1\n)\nselect count(*)::int as inserted from added;\n"
    ))
}

async fn user_id(
    work: &Workspace,
    job: &Job,
    target: &Target,
    email: &str,
) -> Result<Option<Uuid>> {
    if email.is_empty() {
        return Ok(None);
    }
    if email.len() > 320 || email.chars().any(char::is_control) || !email.contains('@') {
        return Err(Problem::new(
            400,
            "Enter the email of an existing test account.",
        ));
    }
    let query = format!(
        "select id::text from auth.users where lower(email) = lower({}) limit 2",
        literal(email)
    );
    let users = work.query(job, target, &query, true).await?;
    let [user] = users.as_slice() else {
        return Err(Problem::new(
            422,
            "The email must match one existing Supabase Auth user.",
        ));
    };
    let id = required(user, "id")?
        .parse()
        .map_err(|_| Problem::new(502, "The Supabase Auth user ID is invalid."))?;
    Ok(Some(id))
}

pub(super) async fn operation(
    work: &Workspace,
    job: &Job,
    projects: &Projects,
    project: &Project,
    target: &Target,
    input: &Value,
) -> Result<Value> {
    if input["action"] == "sample-tables" {
        return Ok(json!({"tables":work.query(job, target, TABLES, true).await?}));
    }
    let table = required(input, "table")?;
    if table.is_empty() || table.len() > 63 || table.contains('\0') {
        return Err(Problem::new(400, "Choose a table in the public schema."));
    }
    let count = required(input, "count")?
        .parse::<u64>()
        .ok()
        .filter(|count| (1..=20).contains(count))
        .ok_or_else(|| Problem::new(400, "Choose between 1 and 20 sample rows."))?;
    let insert = input["action"] == "insert-sample";
    let batch = if insert {
        required(input, "batch")?
            .parse::<Uuid>()
            .map_err(|_| Problem::new(400, "Preview the sample rows first."))?
    } else {
        Uuid::new_v4()
    };
    let receipt_path = projects
        .home
        .join("supabase")
        .join("sample-data")
        .join(&project.id)
        .join(format!("{batch}.json"));
    if insert && let Some(receipt) = files::read_json::<Value>(&receipt_path)? {
        if receipt["review"] == input["review"] && receipt["inserted"].is_u64() {
            return Ok(json!({"inserted":receipt["inserted"]}));
        }
        return Err(Problem::new(
            409,
            "This batch already started. Check the database before generating another batch.",
        ));
    }
    let email = input["email"].as_str().unwrap_or_default().trim();
    let columns = work.query(job, target, &column_query(table), true).await?;
    let user = user_id(work, job, target, email).await?;
    let sql = plan(table, &columns, user, count, batch)?;
    let review = files::revision(serde_json::to_vec(&json!([target, columns, sql]))?);
    if !insert {
        return Ok(json!({"sql":sql,"review":review,"batch":batch.to_string()}));
    }
    if input["review"] != review {
        return Err(Problem::new(
            409,
            "The schema or sample rows changed. Preview them again.",
        ));
    }
    // Keep a local receipt before sending the write. A stopped command may have
    // committed on the database, so retrying an unknown batch could add duplicates.
    files::atomic_create_mode(
        &receipt_path,
        &serde_json::to_vec(&json!({"review":review}))?,
        0o600,
    )?;
    let rows = work.query(job, target, &sql, false).await?;
    let inserted = rows
        .first()
        .and_then(|row| row["inserted"].as_u64())
        .ok_or_else(|| {
            Problem::new(
                502,
                "The database did not confirm how many rows it inserted.",
            )
        })?;
    files::write_json(&receipt_path, &json!({"review":review,"inserted":inserted}))?;
    Ok(json!({"inserted":inserted}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_sql_preserves_quoted_names_and_existing_owner() {
        let user = Uuid::from_u128(1);
        let batch = Uuid::from_u128(2);
        let columns = [
            json!({"name":"id","type":"int8","automatic":true,"required":true}),
            json!({"name":"owner","type":"uuid","foreign_key":true,"auth_user":true,"required":true}),
            json!({"name":"entry \"title\"","type":"text","required":true}),
            json!({"name":"status","type":"task_status","required":true,"enum_value":"user's own"}),
        ];
        let sql = plan("QA Tasks", &columns, Some(user), 2, batch).unwrap();
        assert!(sql.contains(
            "insert into public.\"QA Tasks\" (\"owner\", \"entry \"\"title\"\"\", \"status\")"
        ));
        assert_eq!(sql.matches(&user.to_string()).count(), 2);
        assert!(sql.contains("E'user''s own'"));
        assert!(plan("QA Tasks", &columns, None, 2, batch).is_err());
    }
}
