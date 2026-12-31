use crate::auth;

fn sanitize_backend(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_' | '[' | ']'))
        .collect();
    if cleaned.is_empty() {
        "127.0.0.1".into()
    } else {
        cleaned
    }
}

fn sanitize_listen(listen_port: &str) -> String {
    let trimmed = listen_port.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        trimmed.to_string()
    } else {
        "9000".into()
    }
}

pub fn build_nginx_config(backend: &str, prefix: &str, listen_port: &str) -> String {
    let backend = sanitize_backend(backend);
    let prefix = auth::sanitize_prefix(prefix);
    let listen = sanitize_listen(listen_port);
    let mut lines: Vec<String> = vec![
        "server {".into(),
        format!("    listen {listen};"),
        String::new(),
    ];
    if prefix.is_empty() {
        lines.push("    location / {".into());
    } else {
        lines.push(format!("    location = {prefix} {{"));
        lines.push(format!("        return 301 {prefix}/;"));
        lines.push("    }".into());
        lines.push(String::new());
        lines.push(format!("    location {prefix}/ {{"));
    }
    lines.push(format!("        proxy_pass http://{backend}/;"));
    if !prefix.is_empty() {
        lines.push(format!(
            "        proxy_set_header X-Forwarded-Prefix {prefix};"
        ));
    }
    lines.push("        proxy_set_header Host $host;".into());
    lines.push("        proxy_set_header X-Real-IP $remote_addr;".into());
    lines.push("        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;".into());
    lines.push("        proxy_set_header X-Forwarded-Proto $scheme;".into());
    lines.push("        proxy_http_version 1.1;".into());
    lines.push("        proxy_read_timeout 3600s;".into());
    lines.push("        proxy_send_timeout 3600s;".into());
    lines.push("        client_max_body_size 0;".into());
    lines.push("        proxy_request_buffering off;".into());
    lines.push("    }".into());
    lines.push(String::new());
    lines.push("    gzip on;".into());
    lines.push(
        "    gzip_types text/css application/javascript application/json image/svg+xml;".into(),
    );
    lines.push("    gzip_min_length 2048;".into());
    lines.push("}".into());
    lines.join("\n")
}

pub fn build_iis_config(backend: &str, prefix: &str) -> String {
    let backend = sanitize_backend(backend);
    let prefix = auth::sanitize_prefix(prefix);
    let trimmed = prefix.trim_start_matches('/');
    let mut lines: Vec<String> = vec![
        r#"<?xml version="1.0" encoding="UTF-8"?>"#.into(),
        "<!-- 前置条件：安装 IIS URL Rewrite 与 ARR (Application Request Routing) 并启用 Proxy -->"
            .into(),
    ];
    if !prefix.is_empty() {
        lines.push(
            "<!-- 需在 IIS「URL 重写 -> 查看服务器变量」中允许：HTTP_X_FORWARDED_PREFIX、HTTP_X_REAL_IP -->"
                .into(),
        );
    } else {
        lines.push(
            "<!-- 需在 IIS「URL 重写 -> 查看服务器变量」中允许：HTTP_X_REAL_IP -->".into(),
        );
    }
    lines.push("<configuration>".into());
    lines.push("  <system.webServer>".into());
    lines.push("    <security>".into());
    lines.push("      <requestFiltering>".into());
    lines.push(r#"        <requestLimits maxAllowedContentLength="4294967295" />"#.into());
    lines.push("      </requestFiltering>".into());
    lines.push("    </security>".into());
    lines.push("    <rewrite>".into());
    lines.push("      <rules>".into());
    if !prefix.is_empty() {
        lines.push(r#"        <rule name="NetFile Redirect Prefix" stopProcessing="true">"#.into());
        lines.push(format!(r#"          <match url="^{trimmed}$" />"#));
        lines.push(format!(
            r#"          <action type="Redirect" url="{prefix}/" redirectType="Permanent" />"#
        ));
        lines.push("        </rule>".into());
        lines.push(r#"        <rule name="NetFile Reverse Proxy" stopProcessing="true">"#.into());
        lines.push(format!(r#"          <match url="^{trimmed}/(.*)" />"#));
        lines.push("          <serverVariables>".into());
        lines.push(format!(
            r#"            <set name="HTTP_X_FORWARDED_PREFIX" value="{prefix}" />"#
        ));
        lines.push(r#"            <set name="HTTP_X_REAL_IP" value="{REMOTE_ADDR}" />"#.into());
        lines.push("          </serverVariables>".into());
        lines.push(format!(
            r#"          <action type="Rewrite" url="http://{backend}/{{R:1}}" />"#
        ));
        lines.push("        </rule>".into());
    } else {
        lines.push(r#"        <rule name="NetFile Reverse Proxy" stopProcessing="true">"#.into());
        lines.push(r#"          <match url="(.*)" />"#.into());
        lines.push("          <serverVariables>".into());
        lines.push(r#"            <set name="HTTP_X_REAL_IP" value="{REMOTE_ADDR}" />"#.into());
        lines.push("          </serverVariables>".into());
        lines.push(format!(
            r#"          <action type="Rewrite" url="http://{backend}/{{R:1}}" />"#
        ));
        lines.push("        </rule>".into());
    }
    lines.push("      </rules>".into());
    lines.push("    </rewrite>".into());
    lines.push("  </system.webServer>".into());
    lines.push("</configuration>".into());
    lines.join("\n")
}

pub fn build_caddy_config(backend: &str, prefix: &str, listen_port: &str) -> String {
    let backend = sanitize_backend(backend);
    let prefix = auth::sanitize_prefix(prefix);
    let listen = sanitize_listen(listen_port);
    let mut lines: Vec<String> = vec![format!(":{listen} {{")];
    if prefix.is_empty() {
        lines.push(format!("    reverse_proxy http://{backend} {{"));
        lines.push("        header_up X-Real-IP {remote_host}".into());
        lines.push("        flush_interval -1".into());
        lines.push("    }".into());
    } else {
        lines.push(format!("    redir {prefix} {prefix}/ 301"));
        lines.push(format!("    handle_path {prefix}/* {{"));
        lines.push(format!("        reverse_proxy http://{backend} {{"));
        lines.push(format!("            header_up X-Forwarded-Prefix {prefix}"));
        lines.push("            header_up X-Real-IP {remote_host}".into());
        lines.push("            flush_interval -1".into());
        lines.push("        }".into());
        lines.push("    }".into());
    }
    lines.push("}".into());
    lines.join("\n")
}

pub fn build_apache_config(backend: &str, prefix: &str, listen_port: &str) -> String {
    let backend = sanitize_backend(backend);
    let prefix = auth::sanitize_prefix(prefix);
    let listen = sanitize_listen(listen_port);
    let mut lines: Vec<String> = vec![
        "# 需启用模块：mod_proxy、mod_proxy_http、mod_headers".into(),
        format!("<VirtualHost *:{listen}>"),
        "    ProxyPreserveHost On".into(),
        "    ProxyRequests Off".into(),
        "    LimitRequestBody 0".into(),
        "    ProxyTimeout 3600".into(),
        String::new(),
    ];
    if prefix.is_empty() {
        lines.push(r#"    RequestHeader set X-Real-IP "%{REMOTE_ADDR}s""#.into());
        lines.push(format!("    ProxyPass / http://{backend}/ nocanon"));
        lines.push(format!("    ProxyPassReverse / http://{backend}/"));
    } else {
        lines.push(format!("    RedirectMatch 301 ^{prefix}$ {prefix}/"));
        lines.push(format!("    <Location {prefix}/>"));
        lines.push(format!(
            r#"        RequestHeader set X-Forwarded-Prefix "{prefix}""#
        ));
        lines.push(r#"        RequestHeader set X-Real-IP "%{REMOTE_ADDR}s""#.into());
        lines.push(format!("        ProxyPass http://{backend}/ nocanon"));
        lines.push(format!("        ProxyPassReverse http://{backend}/"));
        lines.push("    </Location>".into());
    }
    lines.push("</VirtualHost>".into());
    lines.join("\n")
}

pub fn build_proxy_config(kind: &str, backend: &str, prefix: &str, listen_port: &str) -> String {
    match kind.trim().to_ascii_lowercase().as_str() {
        "iis" => build_iis_config(backend, prefix),
        "caddy" => build_caddy_config(backend, prefix, listen_port),
        "apache" => build_apache_config(backend, prefix, listen_port),
        _ => build_nginx_config(backend, prefix, listen_port),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nginx_template() {
        let text = build_nginx_config("192.168.1.2:8888", "/file/", "9000");
        assert!(text.contains("proxy_pass http://192.168.1.2:8888/;"));
        assert!(text.contains("X-Forwarded-Prefix /file;"));
        assert!(text.contains("location = /file {"));
        assert!(text.contains("X-Forwarded-Proto $scheme;"));
    }

    #[test]
    fn root_deployment() {
        let text = build_nginx_config("127.0.0.1:8888", "", "9000");
        assert!(text.contains("location / {"));
        assert!(!text.contains("X-Forwarded-Prefix"));
    }

    #[test]
    fn iis_caddy_apache_templates() {
        let iis = build_proxy_config("iis", "127.0.0.1:8888", "/file", "9000");
        assert!(iis.contains("HTTP_X_FORWARDED_PREFIX"));
        assert!(iis.contains(r#"url="http://127.0.0.1:8888/{R:1}""#));

        let caddy = build_proxy_config("caddy", "127.0.0.1:8888", "/file", "9000");
        assert!(caddy.contains("handle_path /file/*"));
        assert!(caddy.contains("header_up X-Forwarded-Prefix /file"));

        let apache = build_proxy_config("apache", "127.0.0.1:8888", "/file", "9000");
        assert!(apache.contains("ProxyPass http://127.0.0.1:8888/ nocanon"));
        assert!(apache.contains(r#"RequestHeader set X-Forwarded-Prefix "/file""#));
    }
}
