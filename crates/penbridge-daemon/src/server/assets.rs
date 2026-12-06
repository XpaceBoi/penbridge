//! Embedded PWA static assets and HTTP onboarding page.

pub fn static_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    match path {
        "/" | "/index.html" => Some((
            "text/html; charset=utf-8",
            include_bytes!("../../../../web/index.html"),
        )),
        "/styles.css" => Some((
            "text/css; charset=utf-8",
            include_bytes!("../../../../web/styles.css"),
        )),
        "/manifest.webmanifest" => Some((
            "application/manifest+json; charset=utf-8",
            include_bytes!("../../../../web/manifest.webmanifest"),
        )),
        "/sw.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/sw.js"),
        )),
        "/icon.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../../web/icon.svg"),
        )),
        "/src/app.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/app.js"),
        )),
        "/src/proto.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/proto.js"),
        )),
        "/src/video/decoder.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/video/decoder.js"),
        )),
        "/src/input/pencil.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/input/pencil.js"),
        )),
        "/src/input/gestures.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/input/gestures.js"),
        )),
        "/src/components/sidebar.js" => Some((
            "application/javascript; charset=utf-8",
            include_bytes!("../../../../web/src/components/sidebar.js"),
        )),
        _ => None,
    }
}

pub fn cert_onboarding_html(https_url: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>PenBridge Certificate Setup</title>
<style>
  body {{ font-family: -apple-system, BlinkMacSystemFont, system-ui, sans-serif; background: #0b0d12; color: #eef2ff; margin: 0; padding: 24px; }}
  .card {{ max-width: 520px; margin: 24px auto; background: #141925; border: 1px solid rgba(255,255,255,0.12); border-radius: 16px; padding: 24px; }}
  h1 {{ margin-top: 0; font-size: 22px; }}
  ol {{ line-height: 1.65; padding-left: 20px; color: #cbd5e1; }}
  .btn {{ display: inline-block; margin: 10px 8px 10px 0; padding: 12px 18px; border-radius: 10px; background: #4f8cff; color: #fff; text-decoration: none; font-weight: 600; }}
  .btn.secondary {{ background: rgba(255,255,255,0.1); }}
</style>
</head>
<body>
<div class="card">
  <h1>PenBridge iPad Setup</h1>
  <p>iPadOS Safari requires trusting your laptop's local HTTPS certificate once for fullscreen PWA mode and hardware WebCodecs video.</p>
  <ol>
    <li>Tap <strong>Install Certificate Profile</strong> below and allow the download.</li>
    <li>Open <strong>Settings → General → VPN &amp; Device Management</strong> and install <em>PenBridge Local HTTPS Trust</em>.</li>
    <li>Open <strong>Settings → General → About → Certificate Trust Settings</strong> and toggle ON <em>PenBridge Local Root CA</em>.</li>
    <li>Return to Safari and open PenBridge!</li>
  </ol>
  <a class="btn" href="/penbridge-ca.mobileconfig">Install Certificate Profile</a>
  <a class="btn secondary" href="{https_url}">Open PenBridge HTTPS</a>
</div>
</body>
</html>"#
    )
}
