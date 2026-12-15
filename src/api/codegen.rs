//! A request written as code: the same call, in the language the person
//! works in.

use super::model::{PostAuth, Resolved, ResolvedBody};

/// The languages, with the names they go by in the list.
pub const LANGUAGES: [&str; 12] = [
    "cURL",
    "HTTPie",
    "Python (requests)",
    "JavaScript (fetch)",
    "Node.js (axios)",
    "Go (net/http)",
    "PHP (cURL)",
    "Ruby (net/http)",
    "Rust (reqwest)",
    "Java (HttpClient)",
    "C# (HttpClient)",
    "PowerShell",
];

enum Body {
    None,
    Text(String),
    File(String),
    Multipart(Vec<(String, String)>),
}

struct Call {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Body,
    insecure: bool,
    digest: Option<(String, String)>,
}

fn call_of(request: &Resolved) -> Call {
    let headers = request
        .headers
        .iter()
        .filter(|(k, v)| {
            // What the app adds on its own is not part of the code.
            !((k.eq_ignore_ascii_case("user-agent") && v.starts_with("Ardoise/"))
                || (k.eq_ignore_ascii_case("accept") && v == "*/*"))
        })
        .cloned()
        .collect();
    Call {
        method: request.method.as_str().to_string(),
        url: request.url.clone(),
        headers,
        body: match &request.body {
            ResolvedBody::None => Body::None,
            ResolvedBody::Bytes(b) => Body::Text(String::from_utf8_lossy(b).into_owned()),
            ResolvedBody::File(p) => Body::File(p.clone()),
            ResolvedBody::Multipart(f) => Body::Multipart(f.clone()),
        },
        insecure: !request.settings.verify_tls,
        digest: match &request.post_auth {
            PostAuth::Digest { username, password } => Some((username.clone(), password.clone())),
            _ => None,
        },
    }
}

/// A text between double quotes, as C-like languages read it.
fn dq(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A text between single quotes, `\` and `'` escaped (PHP, Ruby).
fn sq(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// A text between single quotes, doubled inside (PowerShell).
fn ps(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A raw string of Rust that holds the text.
fn raw_rust(text: &str) -> String {
    let mut hashes = String::new();
    while text.contains(&format!("\"{hashes}")) {
        hashes.push('#');
    }
    format!("r{hashes}\"{text}\"{hashes}")
}

fn file_part(value: &str) -> Option<&str> {
    value.strip_prefix('@').filter(|p| !p.is_empty())
}

fn python(c: &Call) -> String {
    let mut out = String::from("import requests\n\n");
    out.push_str(&format!("url = {}\n", dq(&c.url)));
    if !c.headers.is_empty() {
        out.push_str("headers = {\n");
        for (k, v) in &c.headers {
            out.push_str(&format!("    {}: {},\n", dq(k), dq(v)));
        }
        out.push_str("}\n");
    }
    let mut args = vec![format!("{}, url", dq(&c.method))];
    if !c.headers.is_empty() {
        args.push("headers=headers".into());
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => {
            out.push_str(&format!("data = {}\n", dq(t)));
            args.push("data=data.encode()".into());
        }
        Body::File(p) => {
            out.push_str(&format!("data = open({}, \"rb\").read()\n", dq(p)));
            args.push("data=data".into());
        }
        Body::Multipart(fields) => {
            let (files, text): (Vec<_>, Vec<_>) =
                fields.iter().partition(|(_, v)| file_part(v).is_some());
            if !text.is_empty() {
                out.push_str("data = {\n");
                for (k, v) in text {
                    out.push_str(&format!("    {}: {},\n", dq(k), dq(v)));
                }
                out.push_str("}\n");
                args.push("data=data".into());
            }
            if !files.is_empty() {
                out.push_str("files = {\n");
                for (k, v) in files {
                    out.push_str(&format!(
                        "    {}: open({}, \"rb\"),\n",
                        dq(k),
                        dq(file_part(v).unwrap_or(""))
                    ));
                }
                out.push_str("}\n");
                args.push("files=files".into());
            }
        }
    }
    if let Some((u, p)) = &c.digest {
        args.push(format!(
            "auth=requests.auth.HTTPDigestAuth({}, {})",
            dq(u),
            dq(p)
        ));
    }
    if c.insecure {
        args.push("verify=False".into());
    }
    out.push_str(&format!(
        "\nresponse = requests.request({})\n",
        args.join(", ")
    ));
    out.push_str("print(response.status_code)\nprint(response.text)\n");
    out
}

fn javascript(c: &Call) -> String {
    let mut out = String::new();
    let mut options = vec![format!("  method: {}", dq(&c.method))];
    if !c.headers.is_empty() {
        let list: Vec<String> = c
            .headers
            .iter()
            .map(|(k, v)| format!("    {}: {}", dq(k), dq(v)))
            .collect();
        options.push(format!("  headers: {{\n{}\n  }}", list.join(",\n")));
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => options.push(format!("  body: {}", dq(t))),
        Body::File(p) => {
            out.push_str(&format!(
                "// Read the file {} into `file` (a Blob, a Buffer).\n",
                dq(p)
            ));
            options.push("  body: file".into());
        }
        Body::Multipart(fields) => {
            out.push_str("const form = new FormData();\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => out.push_str(&format!(
                        "form.append({}, fileInput.files[0]); // {}\n",
                        dq(k),
                        p
                    )),
                    None => out.push_str(&format!("form.append({}, {});\n", dq(k), dq(v))),
                }
            }
            out.push('\n');
            options.push("  body: form".into());
        }
    }
    out.push_str(&format!(
        "const response = await fetch({}, {{\n{}\n}});\n",
        dq(&c.url),
        options.join(",\n")
    ));
    out.push_str("console.log(response.status);\nconsole.log(await response.text());\n");
    out
}

fn axios(c: &Call) -> String {
    let mut out = String::from("const axios = require(\"axios\");\n");
    let mut options = vec![
        format!("  method: {}", dq(&c.method.to_ascii_lowercase())),
        format!("  url: {}", dq(&c.url)),
    ];
    if !c.headers.is_empty() {
        let list: Vec<String> = c
            .headers
            .iter()
            .map(|(k, v)| format!("    {}: {}", dq(k), dq(v)))
            .collect();
        options.push(format!("  headers: {{\n{}\n  }}", list.join(",\n")));
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => options.push(format!("  data: {}", dq(t))),
        Body::File(p) => {
            out.push_str("const fs = require(\"fs\");\n");
            options.push(format!("  data: fs.readFileSync({})", dq(p)));
        }
        Body::Multipart(fields) => {
            out.push_str("const fs = require(\"fs\");\nconst form = new FormData();\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => out.push_str(&format!(
                        "form.append({}, new Blob([fs.readFileSync({})]));\n",
                        dq(k),
                        dq(p)
                    )),
                    None => out.push_str(&format!("form.append({}, {});\n", dq(k), dq(v))),
                }
            }
            options.push("  data: form".into());
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str("// Digest: add the `axios-digest-auth` package, or sign in by hand.\n");
        out.push_str(&format!("// user {} password {}\n", dq(u), dq(p)));
    }
    if c.insecure {
        out.push_str("const https = require(\"https\");\n");
        options.push("  httpsAgent: new https.Agent({ rejectUnauthorized: false })".into());
    }
    out.push_str(&format!(
        "\nconst response = await axios.request({{\n{}\n}});\n",
        options.join(",\n")
    ));
    out.push_str("console.log(response.status);\nconsole.log(response.data);\n");
    out
}

fn go(c: &Call) -> String {
    let mut imports = vec!["fmt", "io", "net/http"];
    let mut body_code = String::new();
    let mut reader = "nil".to_string();
    match &c.body {
        Body::None => {}
        Body::Text(t) => {
            imports.push("strings");
            reader = format!("strings.NewReader({})", dq(t));
        }
        Body::File(p) => {
            imports.push("os");
            body_code.push_str(&format!(
                "\tfile, err := os.Open({})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer file.Close()\n\n",
                dq(p)
            ));
            reader = "file".into();
        }
        Body::Multipart(fields) => {
            imports.extend(["bytes", "mime/multipart", "os"]);
            body_code
                .push_str("\tvar buffer bytes.Buffer\n\twriter := multipart.NewWriter(&buffer)\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => body_code.push_str(&format!(
                        "\t{{\n\t\tpart, _ := writer.CreateFormFile({}, {})\n\t\tfile, err := os.Open({})\n\t\tif err != nil {{\n\t\t\tpanic(err)\n\t\t}}\n\t\tio.Copy(part, file)\n\t\tfile.Close()\n\t}}\n",
                        dq(k), dq(p), dq(p)
                    )),
                    None => body_code.push_str(&format!(
                        "\twriter.WriteField({}, {})\n",
                        dq(k),
                        dq(v)
                    )),
                }
            }
            body_code.push_str("\twriter.Close()\n\n");
            reader = "&buffer".into();
        }
    }
    if c.insecure {
        imports.extend(["crypto/tls"]);
    }
    imports.sort();
    imports.dedup();
    let mut out = String::from("package main\n\nimport (\n");
    for i in imports {
        out.push_str(&format!("\t{}\n", dq(i)));
    }
    out.push_str(")\n\nfunc main() {\n");
    out.push_str(&body_code);
    out.push_str(&format!(
        "\treq, err := http.NewRequest({}, {}, {reader})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n",
        dq(&c.method),
        dq(&c.url)
    ));
    for (k, v) in &c.headers {
        out.push_str(&format!("\treq.Header.Set({}, {})\n", dq(k), dq(v)));
    }
    if matches!(c.body, Body::Multipart(_)) {
        out.push_str("\treq.Header.Set(\"Content-Type\", writer.FormDataContentType())\n");
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "\t// Digest: answer the challenge of the server (user {}, password {}).\n",
            dq(u),
            dq(p)
        ));
    }
    if c.insecure {
        out.push_str("\tclient := &http.Client{Transport: &http.Transport{TLSClientConfig: &tls.Config{InsecureSkipVerify: true}}}\n");
    } else {
        out.push_str("\tclient := &http.Client{}\n");
    }
    out.push_str("\tres, err := client.Do(req)\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tdefer res.Body.Close()\n\n\tbody, _ := io.ReadAll(res.Body)\n\tfmt.Println(res.StatusCode)\n\tfmt.Println(string(body))\n}\n");
    out
}

fn php(c: &Call) -> String {
    let mut out = String::from("<?php\n$ch = curl_init();\n");
    out.push_str(&format!("curl_setopt($ch, CURLOPT_URL, {});\n", sq(&c.url)));
    out.push_str("curl_setopt($ch, CURLOPT_RETURNTRANSFER, true);\n");
    out.push_str(&format!(
        "curl_setopt($ch, CURLOPT_CUSTOMREQUEST, {});\n",
        sq(&c.method)
    ));
    if !c.headers.is_empty() {
        out.push_str("curl_setopt($ch, CURLOPT_HTTPHEADER, [\n");
        for (k, v) in &c.headers {
            out.push_str(&format!("    {},\n", sq(&format!("{k}: {v}"))));
        }
        out.push_str("]);\n");
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!(
            "curl_setopt($ch, CURLOPT_POSTFIELDS, {});\n",
            sq(t)
        )),
        Body::File(p) => out.push_str(&format!(
            "curl_setopt($ch, CURLOPT_POSTFIELDS, file_get_contents({}));\n",
            sq(p)
        )),
        Body::Multipart(fields) => {
            out.push_str("curl_setopt($ch, CURLOPT_POSTFIELDS, [\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => {
                        out.push_str(&format!("    {} => new CURLFile({}),\n", sq(k), sq(p)))
                    }
                    None => out.push_str(&format!("    {} => {},\n", sq(k), sq(v))),
                }
            }
            out.push_str("]);\n");
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "curl_setopt($ch, CURLOPT_HTTPAUTH, CURLAUTH_DIGEST);\ncurl_setopt($ch, CURLOPT_USERPWD, {});\n",
            sq(&format!("{u}:{p}"))
        ));
    }
    if c.insecure {
        out.push_str("curl_setopt($ch, CURLOPT_SSL_VERIFYPEER, false);\n");
    }
    out.push_str("$response = curl_exec($ch);\necho curl_getinfo($ch, CURLINFO_HTTP_CODE) . \"\\n\";\necho $response;\ncurl_close($ch);\n");
    out
}

fn ruby(c: &Call) -> String {
    let class = match c.method.as_str() {
        "GET" => "Get",
        "POST" => "Post",
        "PUT" => "Put",
        "PATCH" => "Patch",
        "DELETE" => "Delete",
        "HEAD" => "Head",
        _ => "Options",
    };
    let mut out = String::from("require \"net/http\"\nrequire \"uri\"\n\n");
    out.push_str(&format!("uri = URI({})\n", sq(&c.url)));
    out.push_str(&format!("request = Net::HTTP::{class}.new(uri)\n"));
    for (k, v) in &c.headers {
        out.push_str(&format!("request[{}] = {}\n", sq(k), sq(v)));
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!("request.body = {}\n", sq(t))),
        Body::File(p) => out.push_str(&format!("request.body = File.binread({})\n", sq(p))),
        Body::Multipart(fields) => {
            let list: Vec<String> = fields
                .iter()
                .map(|(k, v)| match file_part(v) {
                    Some(p) => format!("[{}, File.open({})]", sq(k), sq(p)),
                    None => format!("[{}, {}]", sq(k), sq(v)),
                })
                .collect();
            out.push_str(&format!(
                "request.set_form([{}], \"multipart/form-data\")\n",
                list.join(", ")
            ));
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "# Digest: answer the challenge of the server (user {}, password {}).\n",
            sq(u),
            sq(p)
        ));
    }
    out.push_str(
        "\nresponse = Net::HTTP.start(uri.hostname, uri.port, use_ssl: uri.scheme == \"https\"",
    );
    if c.insecure {
        out.push_str(", verify_mode: OpenSSL::SSL::VERIFY_NONE");
    }
    out.push_str(
        ") do |http|\n  http.request(request)\nend\nputs response.code\nputs response.body\n",
    );
    out
}

fn rust(c: &Call) -> String {
    let mut out = String::from(
        "use reqwest::Client;\n\n#[tokio::main]\nasync fn main() -> Result<(), reqwest::Error> {\n",
    );
    if c.insecure {
        out.push_str(
            "    let client = Client::builder().danger_accept_invalid_certs(true).build()?;\n",
        );
    } else {
        out.push_str("    let client = Client::new();\n");
    }
    out.push_str(&format!(
        "    let mut request = client.request(reqwest::Method::{}, {});\n",
        c.method,
        dq(&c.url)
    ));
    for (k, v) in &c.headers {
        out.push_str(&format!(
            "    request = request.header({}, {});\n",
            dq(k),
            dq(v)
        ));
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!(
            "    request = request.body({}.to_string());\n",
            raw_rust(t)
        )),
        Body::File(p) => out.push_str(&format!(
            "    request = request.body(std::fs::read({}).unwrap());\n",
            dq(p)
        )),
        Body::Multipart(fields) => {
            out.push_str("    let form = reqwest::multipart::Form::new()\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => out.push_str(&format!(
                        "        .part({}, reqwest::multipart::Part::bytes(std::fs::read({}).unwrap()).file_name({}))\n",
                        dq(k), dq(p), dq(p)
                    )),
                    None => out.push_str(&format!("        .text({}, {})\n", dq(k), dq(v))),
                }
            }
            out.push_str("        ;\n    request = request.multipart(form);\n");
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "    // Digest: answer the challenge of the server (user {}, password {}).\n",
            dq(u),
            dq(p)
        ));
    }
    out.push_str("    let response = request.send().await?;\n    println!(\"{}\", response.status());\n    println!(\"{}\", response.text().await?);\n    Ok(())\n}\n");
    out
}

fn java(c: &Call) -> String {
    let mut out = String::from("import java.net.URI;\nimport java.net.http.HttpClient;\nimport java.net.http.HttpRequest;\nimport java.net.http.HttpResponse;\n");
    let publisher = match &c.body {
        Body::None => "HttpRequest.BodyPublishers.noBody()".to_string(),
        Body::Text(t) => format!("HttpRequest.BodyPublishers.ofString({})", dq(t)),
        Body::File(p) => {
            out.push_str("import java.nio.file.Path;\n");
            format!("HttpRequest.BodyPublishers.ofFile(Path.of({}))", dq(p))
        }
        Body::Multipart(_) => "HttpRequest.BodyPublishers.noBody() /* multipart: the JDK has no builder for it, build the body by hand */".to_string(),
    };
    out.push_str("\npublic class Main {\n    public static void main(String[] args) throws Exception {\n        HttpClient client = HttpClient.newHttpClient();\n");
    out.push_str(&format!(
        "        HttpRequest.Builder builder = HttpRequest.newBuilder(URI.create({}))\n            .method({}, {publisher});\n",
        dq(&c.url),
        dq(&c.method)
    ));
    for (k, v) in &c.headers {
        out.push_str(&format!("        builder.header({}, {});\n", dq(k), dq(v)));
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "        // Digest: answer the challenge of the server (user {}, password {}).\n",
            dq(u),
            dq(p)
        ));
    }
    if c.insecure {
        out.push_str("        // The server certificate is not verified in the app: give `client` an SSLContext that trusts it.\n");
    }
    out.push_str("        HttpResponse<String> response = client.send(builder.build(), HttpResponse.BodyHandlers.ofString());\n        System.out.println(response.statusCode());\n        System.out.println(response.body());\n    }\n}\n");
    out
}

fn csharp(c: &Call) -> String {
    let mut out = String::from("using System;\nusing System.Net.Http;\nusing System.Text;\n\n");
    out.push_str("var handler = new HttpClientHandler();\n");
    if c.insecure {
        out.push_str("handler.ServerCertificateCustomValidationCallback = HttpClientHandler.DangerousAcceptAnyServerCertificateValidator;\n");
    }
    out.push_str("using var client = new HttpClient(handler);\n");
    out.push_str(&format!(
        "var request = new HttpRequestMessage(new HttpMethod({}), {});\n",
        dq(&c.method),
        dq(&c.url)
    ));
    let body_type = c
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone());
    for (k, v) in &c.headers {
        if k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        out.push_str(&format!(
            "request.Headers.TryAddWithoutValidation({}, {});\n",
            dq(k),
            dq(v)
        ));
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!(
            "request.Content = new StringContent({}, Encoding.UTF8{});\n",
            dq(t),
            body_type
                .as_deref()
                .map(|t| format!(", {}", dq(t.split(';').next().unwrap_or(t).trim())))
                .unwrap_or_default()
        )),
        Body::File(p) => out.push_str(&format!(
            "request.Content = new ByteArrayContent(System.IO.File.ReadAllBytes({}));\n",
            dq(p)
        )),
        Body::Multipart(fields) => {
            out.push_str("var form = new MultipartFormDataContent();\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => out.push_str(&format!(
                        "form.Add(new ByteArrayContent(System.IO.File.ReadAllBytes({})), {}, {});\n",
                        dq(p), dq(k), dq(p)
                    )),
                    None => out.push_str(&format!("form.Add(new StringContent({}), {});\n", dq(v), dq(k))),
                }
            }
            out.push_str("request.Content = form;\n");
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "// Digest: use a NetworkCredential in the handler (user {}, password {}).\n",
            dq(u),
            dq(p)
        ));
    }
    out.push_str("var response = await client.SendAsync(request);\nConsole.WriteLine((int)response.StatusCode);\nConsole.WriteLine(await response.Content.ReadAsStringAsync());\n");
    out
}

fn powershell(c: &Call) -> String {
    let mut out = String::new();
    if !c.headers.is_empty() {
        out.push_str("$headers = @{\n");
        for (k, v) in &c.headers {
            out.push_str(&format!("    {} = {}\n", ps(k), ps(v)));
        }
        out.push_str("}\n");
    }
    let mut args = format!("Invoke-WebRequest -Method {} -Uri {}", c.method, ps(&c.url));
    if !c.headers.is_empty() {
        args.push_str(" -Headers $headers");
    }
    match &c.body {
        Body::None => {}
        Body::Text(t) => args.push_str(&format!(" -Body {}", ps(t))),
        Body::File(p) => args.push_str(&format!(" -InFile {}", ps(p))),
        Body::Multipart(fields) => {
            out.push_str("$form = @{\n");
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => out.push_str(&format!("    {} = Get-Item -Path {}\n", ps(k), ps(p))),
                    None => out.push_str(&format!("    {} = {}\n", ps(k), ps(v))),
                }
            }
            out.push_str("}\n");
            args.push_str(" -Form $form");
        }
    }
    if let Some((u, p)) = &c.digest {
        out.push_str(&format!(
            "# Digest: answer the challenge of the server (user {}, password {}).\n",
            ps(u),
            ps(p)
        ));
    }
    if c.insecure {
        args.push_str(" -SkipCertificateCheck");
    }
    out.push_str(&args);
    out.push('\n');
    out
}

fn httpie(c: &Call) -> String {
    let q = |t: &str| format!("'{}'", t.replace('\'', "'\\''"));
    let mut parts = vec!["http".to_string()];
    if c.insecure {
        parts.push("--verify=no".into());
    }
    if let Some((u, p)) = &c.digest {
        parts.push(format!(
            "--auth-type=digest --auth {}",
            q(&format!("{u}:{p}"))
        ));
    }
    let multipart = matches!(c.body, Body::Multipart(_));
    if multipart {
        parts.push("--form".into());
    }
    parts.push(c.method.clone());
    parts.push(q(&c.url));
    for (k, v) in &c.headers {
        if multipart && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        parts.push(q(&format!("{k}:{v}")));
    }
    let mut out = String::new();
    match &c.body {
        Body::None => {}
        Body::Text(t) => out.push_str(&format!("printf %s {} | ", q(t))),
        Body::File(p) => out.push_str(&format!("cat {} | ", q(p))),
        Body::Multipart(fields) => {
            for (k, v) in fields {
                match file_part(v) {
                    Some(p) => parts.push(q(&format!("{k}@{p}"))),
                    None => parts.push(q(&format!("{k}={v}"))),
                }
            }
        }
    }
    out.push_str(&parts.join(" "));
    out.push('\n');
    out
}

/// The request as code in a language of `LANGUAGES`.
pub fn generate(language: &str, request: &Resolved) -> String {
    let c = call_of(request);
    match language {
        "HTTPie" => httpie(&c),
        "Python (requests)" => python(&c),
        "JavaScript (fetch)" => javascript(&c),
        "Node.js (axios)" => axios(&c),
        "Go (net/http)" => go(&c),
        "PHP (cURL)" => php(&c),
        "Ruby (net/http)" => ruby(&c),
        "Rust (reqwest)" => rust(&c),
        "Java (HttpClient)" => java(&c),
        "C# (HttpClient)" => csharp(&c),
        "PowerShell" => powershell(&c),
        _ => super::curl::export(request),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::model::{Method, Settings};

    fn request(body: ResolvedBody) -> Resolved {
        Resolved {
            method: Method::Post,
            url: "https://api.test/items?q=a b".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Key".into(), "va\"lue".into()),
                ("User-Agent".into(), "Ardoise/1.0".into()),
                ("Accept".into(), "*/*".into()),
            ],
            body,
            settings: Settings::default(),
            missing: vec![],
            post_auth: PostAuth::None,
            errors: vec![],
        }
    }

    #[test]
    fn every_language_tells_the_address_the_method_and_the_headers() {
        let r = request(ResolvedBody::Bytes(br#"{"a": "it's"}"#.to_vec()));
        for language in LANGUAGES {
            let code = generate(language, &r);
            assert!(code.contains("api.test/items?q=a b"), "{language}\n{code}");
            assert!(code.to_uppercase().contains("POST"), "{language}\n{code}");
            assert!(code.contains("X-Key"), "{language}\n{code}");
            assert!(code.contains("application/json"), "{language}\n{code}");
            // What the app adds by itself is left out.
            assert!(!code.contains("Ardoise/"), "{language}\n{code}");
        }
    }

    #[test]
    fn the_quotes_of_each_language_hold_what_is_inside() {
        let r = request(ResolvedBody::Bytes(br#"{"a": "it's"}"#.to_vec()));
        assert!(generate("Python (requests)", &r).contains(r#""X-Key": "va\"lue""#));
        assert!(generate("Python (requests)", &r).contains(r#"data = "{\"a\": \"it's\"}""#));
        assert!(generate("PHP (cURL)", &r).contains(r#"'X-Key: va"lue'"#));
        assert!(generate("PHP (cURL)", &r).contains(r#"'{"a": "it\'s"}'"#));
        assert!(generate("PowerShell", &r).contains(r#"'{"a": "it''s"}'"#));
        assert!(generate("Ruby (net/http)", &r).contains("Net::HTTP::Post"));
        assert!(generate("Rust (reqwest)", &r).contains("reqwest::Method::POST"));
        assert!(generate("Rust (reqwest)", &r).contains(r##"r#"{"a": "it's"}"#"##));
        assert!(generate("Go (net/http)", &r).contains("strings.NewReader"));
        assert!(generate("HTTPie", &r).starts_with("printf %s"));
        assert!(generate("cURL", &r).starts_with("curl -X POST"));
        assert!(generate("Unknown", &r).starts_with("curl"));
    }

    #[test]
    fn files_parts_and_options_are_told() {
        let multi = request(ResolvedBody::Multipart(vec![
            ("name".into(), "ann".into()),
            ("photo".into(), "@/tmp/p.png".into()),
        ]));
        for language in [
            "Python (requests)",
            "JavaScript (fetch)",
            "Node.js (axios)",
            "Go (net/http)",
            "PHP (cURL)",
            "Ruby (net/http)",
            "Rust (reqwest)",
            "C# (HttpClient)",
            "PowerShell",
            "HTTPie",
            "cURL",
        ] {
            let code = generate(language, &multi);
            assert!(
                code.contains("photo") && code.contains("ann"),
                "{language}\n{code}"
            );
        }
        assert!(generate("Python (requests)", &multi).contains("files=files"));
        let mut insecure = request(ResolvedBody::File("/tmp/x.bin".into()));
        insecure.settings.verify_tls = false;
        insecure.post_auth = PostAuth::Digest {
            username: "u".into(),
            password: "p".into(),
        };
        assert!(generate("Python (requests)", &insecure).contains("verify=False"));
        assert!(generate("Python (requests)", &insecure).contains("HTTPDigestAuth(\"u\", \"p\")"));
        assert!(generate("PHP (cURL)", &insecure).contains("CURLAUTH_DIGEST"));
        assert!(generate("HTTPie", &insecure).contains("--auth-type=digest"));
        assert!(generate("Go (net/http)", &insecure).contains("InsecureSkipVerify"));
        assert!(generate("Rust (reqwest)", &insecure).contains("danger_accept_invalid_certs"));
        assert!(generate("C# (HttpClient)", &insecure)
            .contains("DangerousAcceptAnyServerCertificateValidator"));
        assert!(generate("PowerShell", &insecure).contains("-SkipCertificateCheck"));
        assert!(generate("Java (HttpClient)", &multi).contains("multipart"));
    }
}
