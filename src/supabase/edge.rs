use super::*;

const FUNCTIONS: &str = "supabase/functions";
const STARTER: &str = "Deno.serve(() => Response.json({ message: \"Hello from Supabase\" }));\n";

fn valid_name(name: &str) -> bool {
    name.len() <= 63
        && name.starts_with(|character: char| character.is_ascii_lowercase())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn name(input: &Value) -> Result<&str> {
    let name = required(input, "name")?.trim();
    if !valid_name(name) {
        return Err(Problem::new(
            400,
            "Use a function name starting with a lowercase letter and up to 63 lowercase letters, numbers, hyphens or underscores.",
        ));
    }
    Ok(name)
}

pub(super) fn functions(project: &Project) -> Result<Vec<String>> {
    let probe = files::project_file(&project.root, &format!("{FUNCTIONS}/function.ts"), true)?;
    let mut names = Vec::new();
    let folders = match fs::read_dir(probe.parent().unwrap()) {
        Ok(folders) => folders,
        Err(error) if files::missing(&error) => return Ok(names),
        Err(error) => return Err(error.into()),
    };
    for folder in folders {
        let folder = folder?;
        let slug = folder.file_name().to_string_lossy().into_owned();
        if !valid_name(&slug) || !folder.file_type()?.is_dir() {
            continue;
        }
        if files::project_file(
            &project.root,
            &format!("{FUNCTIONS}/{slug}/index.ts"),
            false,
        )
        .is_ok()
        {
            names.push(slug);
        }
    }
    names.sort_unstable();
    Ok(names)
}

pub(super) fn create(projects: &Projects, project: &Project, input: &Value) -> Result<Value> {
    let slug = name(input)?;
    let path = format!("{FUNCTIONS}/{slug}/index.ts");
    let source = projects.save(project, &path, STARTER.into(), None)?;
    Ok(json!({"path":source.path}))
}

fn stage(
    work: &Workspace,
    projects: &Projects,
    project: &Project,
    slug: &str,
) -> Result<Vec<(String, Option<String>)>> {
    let folder = format!("{FUNCTIONS}/{slug}");
    let entry = format!("{folder}/index.ts");
    files::project_file(&project.root, &entry, false)?;
    let mut paths = Vec::new();
    for folder in [folder, format!("{FUNCTIONS}/_shared")] {
        let probe = files::project_file(&project.root, &format!("{folder}/index.ts"), true)?;
        let local = probe.parent().unwrap();
        if local.is_dir() {
            let tree = files::walk(local, files::visible_name, false, 256)?;
            if tree.truncated {
                return Err(Problem::new(
                    413,
                    "The function and shared source contain too many files to review.",
                ));
            }
            paths.extend(
                tree.entries
                    .into_iter()
                    .filter(|item| files::is_text(&item.path))
                    .map(|item| format!("{folder}/{}", item.path)),
            );
        }
    }
    for file in ["deno.json", "deno.jsonc", "deno.lock", "import_map.json"] {
        let path = format!("{FUNCTIONS}/{file}");
        match files::project_file(&project.root, &path, false) {
            Ok(_) => paths.push(path),
            Err(error) if error.status.as_u16() == 404 => {}
            Err(error) => return Err(error),
        }
    }
    paths.sort_unstable();
    let mut files = Vec::new();
    for path in paths {
        let source = projects.file(project, &path)?;
        files::atomic_write(&work.path().join(&path), &source.content, 0o600)?;
        files.push((path, source.revision));
    }
    Ok(files)
}

fn secret_file(name: &str, value: &str) -> Result<String> {
    if name.len() > 128
        || !name.starts_with(|character: char| character.is_ascii_alphabetic() || character == '_')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        || name.starts_with("SUPABASE_")
    {
        return Err(Problem::new(
            422,
            "Use an environment name such as SERVICE_API_KEY. SUPABASE_ names are reserved.",
        ));
    }
    if value.is_empty() || value.contains(['\r', '\n', '\0']) {
        return Err(Problem::new(422, "Enter a single-line secret value."));
    }
    let quote = ['\'', '`', '"'].into_iter().find(|quote| {
        !value.contains(*quote) && (*quote != '"' || (!value.contains("\\n") && !value.contains("\\r")))
    }).ok_or_else(|| Problem::new(422, "The Supabase env-file format cannot preserve this combination of quotes and escape characters."))?;
    Ok(format!("{name}={quote}{value}{quote}\n"))
}

pub(super) async fn operation(
    work: &Workspace,
    job: &Job,
    projects: &Projects,
    project: &Project,
    target: &Target,
    input: &Value,
) -> Result<Value> {
    if !matches!(target, Target::Cloud { .. }) {
        return Err(Problem::new(
            422,
            "Choose a Supabase cloud project for Edge deployment and secrets.",
        ));
    }
    let remote = target.argument();
    if input["action"] == "set-secret" {
        let name = required(input, "secretName")?.trim();
        let value = required(input, "secretValue")?;
        let file = work.path().join(".edge-secret.env");
        files::atomic_write(&file, secret_file(name, value)?, 0o600)?;
        let mut command = work.command(["secrets", "set", &remote, "--yes", "--env-file"]);
        command.args.push(file.into_os_string());
        let success = tokio::select! {
            _ = job.cancel.cancelled() => return Err(Problem::new(409, "Supabase command stopped.")),
            output = command.capture(work.path(), 1024 * 1024) => output?.status.success(),
        };
        if !success {
            return Err(Problem::new(
                422,
                "Supabase could not set the secret. Check your CLI account and the selected project's secrets permissions.",
            ));
        }
        return Ok(json!({"name":name}));
    }
    let slug = name(input)?;
    let sources = stage(work, projects, project, slug)?;
    let review = files::revision(serde_json::to_vec(&json!([target, slug, sources]))?);
    if input["action"] == "preview-function" {
        let files = sources.iter().map(|(path, _)| path).collect::<Vec<_>>();
        return Ok(json!({"name":slug,"files":files,"review":review}));
    }
    if input["review"] != review {
        return Err(Problem::new(
            409,
            "The function sources changed. Review the deployment again.",
        ));
    }
    job.log(format!("Deploying {slug} to {}.", target.label()));
    let command = work.command(["functions", "deploy", slug, &remote, "--use-api", "--yes"]);
    job.exec(&command, work.path()).await?;
    Ok(json!({"name":slug}))
}
