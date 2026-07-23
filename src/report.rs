//! Report: the reading-room snapshot. A single self-contained HTML file -
//! summary, collections, kinds, facet coverage, dedup ledger, deep storage,
//! and the full shelf list. No external requests; light/dark via tokens.

use crate::catalog::Library;
use crate::out::human_bytes;
use anyhow::{Context, Result};
use std::fmt::Write as _;
use std::path::Path;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn run(root: &Path, out: &Path) -> Result<()> {
    let lib = Library::open_read(root)?;
    let c = &lib.conn;

    let (items, bytes): (i64, i64) = c.query_row(
        "SELECT count(*), COALESCE(sum(bytes),0) FROM items",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let deep: i64 = c.query_row("SELECT count(*) FROM deep_members", [], |r| r.get(0))?;
    let releases: i64 = c
        .query_row("SELECT count(*) FROM releases", [], |r| r.get(0))
        .unwrap_or(0);
    let verified = lib
        .meta_get("last_verified_result")?
        .unwrap_or_else(|| "never".into());

    let mut html = String::new();
    write!(
        html,
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>library — reading-room snapshot</title>
<style>
:root {{ --bg:#f7f7f5; --surface:#fff; --s2:#f0f0ee; --text:#1a1d23; --soft:#5a6070;
  --line:#e2e2df; --accent:#4f46e5;
  --mono:ui-monospace,"SF Mono",Menlo,Consolas,monospace; color-scheme: light; }}
@media (prefers-color-scheme: dark) {{ :root {{ --bg:#0b0e14; --surface:#12161f;
  --s2:#1a1f2b; --text:#e6e8ee; --soft:#99a0b0; --line:#232937; --accent:#818cf8;
  color-scheme: dark; }} }}
:root[data-theme="light"] {{ --bg:#f7f7f5; --surface:#fff; --s2:#f0f0ee; --text:#1a1d23;
  --soft:#5a6070; --line:#e2e2df; --accent:#4f46e5; color-scheme: light; }}
:root[data-theme="dark"] {{ --bg:#0b0e14; --surface:#12161f; --s2:#1a1f2b; --text:#e6e8ee;
  --soft:#99a0b0; --line:#232937; --accent:#818cf8; color-scheme: dark; }}
* {{ box-sizing:border-box; }} body {{ margin:0; background:var(--bg); color:var(--text);
  font:15px/1.55 system-ui,sans-serif; }}
header {{ display:flex; align-items:baseline; gap:10px; padding:14px 24px;
  border-bottom:1px solid var(--line); }}
header .mark {{ font-family:var(--mono); color:var(--accent); font-weight:600; }}
main {{ max-width:1080px; margin:0 auto; padding:24px 24px 80px; }}
h1 {{ font-size:28px; margin:8px 0 4px; }} .sub {{ color:var(--soft); margin:0 0 18px; }}
h2 {{ font-size:15px; text-transform:uppercase; letter-spacing:.08em; color:var(--accent);
  margin:34px 0 8px; }}
.stats {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(150px,1fr)); gap:12px; }}
.stat {{ background:var(--surface); border:1px solid var(--line); border-radius:12px;
  padding:12px 14px; }}
.stat b {{ display:block; font-family:var(--mono); font-variant-numeric:tabular-nums;
  font-size:20px; }}
.stat span {{ color:var(--soft); font-size:12.5px; }}
.wrap {{ overflow:auto; border:1px solid var(--line); border-radius:12px;
  background:var(--surface); }}
.wrap.tall {{ max-height:420px; }}
table {{ border-collapse:collapse; width:100%; font-size:13px; }}
th {{ position:sticky; top:0; background:var(--s2); text-align:left; font-size:11px;
  text-transform:uppercase; letter-spacing:.06em; color:var(--soft); padding:7px 11px;
  white-space:nowrap; }}
td {{ padding:6px 11px; border-top:1px solid var(--line); white-space:nowrap; }}
td.n {{ font-family:var(--mono); font-variant-numeric:tabular-nums; text-align:right; }}
</style></head><body>
<header><span class="mark">⌂</span><b>the library</b>
<span style="color:var(--soft)">reading-room snapshot</span></header>
<main>
<h1>{items} items · {size}</h1>
<p class="sub">last verification: {verified} · deep-storage members indexed: {deep} · releases recorded: {releases}</p>
<div class="stats">"#,
        items = items,
        size = human_bytes(bytes),
        verified = esc(&verified),
        deep = deep,
        releases = releases,
    )?;

    let kinds: Vec<(String, i64, i64)> = c
        .prepare("SELECT kind, count(*), sum(bytes) FROM items GROUP BY kind ORDER BY 3 DESC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (kind, n, b) in kinds.iter().take(6) {
        write!(
            html,
            r#"<div class="stat"><b>{n}</b><span>{} · {}</span></div>"#,
            esc(kind),
            human_bytes(*b)
        )?;
    }
    html.push_str("</div>");

    html.push_str("<h2>Collections</h2><div class=\"wrap\"><table><tr><th>name</th><th>items</th><th>size</th><th>description</th></tr>");
    let colls: Vec<(String, i64, i64, String)> = c
        .prepare(
            "SELECT c.name, count(i.path), COALESCE(sum(i.bytes),0), c.description
             FROM collections c LEFT JOIN items i ON i.collection=c.name
             GROUP BY c.name ORDER BY c.name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    for (name, n, b, desc) in &colls {
        write!(
            html,
            "<tr><td>{}</td><td class=\"n\">{n}</td><td class=\"n\">{}</td><td>{}</td></tr>",
            esc(name),
            human_bytes(*b),
            esc(desc)
        )?;
    }
    html.push_str("</table></div>");

    html.push_str("<h2>Facet coverage</h2><div class=\"wrap\"><table><tr><th>key</th><th>items</th><th>distinct values</th></tr>");
    let fc: Vec<(String, i64, i64)> = c
        .prepare(
            "SELECT key, count(*), count(DISTINCT value) FROM facets GROUP BY key ORDER BY 2 DESC",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (k, n, dv) in &fc {
        write!(
            html,
            "<tr><td>{}</td><td class=\"n\">{n}</td><td class=\"n\">{dv}</td></tr>",
            esc(k)
        )?;
    }
    html.push_str("</table></div>");

    html.push_str("<h2>Dedup ledger</h2><div class=\"wrap tall\"><table><tr><th>excluded</th><th>reason</th><th>canonical</th></tr>");
    let ledger: Vec<(String, String, String)> = c
        .prepare("SELECT excluded, reason, canonical FROM dedup_ledger")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (e, rr, can) in &ledger {
        write!(
            html,
            "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(e),
            esc(rr),
            esc(can)
        )?;
    }
    html.push_str("</table></div>");

    html.push_str("<h2>Deep storage</h2><div class=\"wrap\"><table><tr><th>archive</th><th>members indexed</th><th>contents</th></tr>");
    let deeps: Vec<(String, String)> = c
        .prepare("SELECT archive, contents FROM deep_storage")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (a, contents) in &deeps {
        let n: i64 = c.query_row(
            "SELECT count(*) FROM deep_members WHERE archive=?1",
            [a],
            |r| r.get(0),
        )?;
        write!(
            html,
            "<tr><td>{}</td><td class=\"n\">{n}</td><td>{}</td></tr>",
            esc(a),
            esc(contents)
        )?;
    }
    html.push_str("</table></div>");

    html.push_str("<h2>Every item on the shelf</h2><div class=\"wrap tall\"><table><tr><th>path</th><th>kind</th><th>bytes</th><th>sha256</th><th>facets</th></tr>");
    let all: Vec<(String, String, i64, String, String)> = c
        .prepare(
            "SELECT i.path, i.kind, i.bytes, i.sha256,
                    COALESCE((SELECT group_concat(f.key || '=' || f.value, ' ')
                              FROM facets f WHERE f.path = i.path), '')
             FROM items i ORDER BY i.path",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    for (p, k, b, sha, f) in &all {
        write!(
            html,
            "<tr><td>{}</td><td>{}</td><td class=\"n\">{b}</td><td class=\"n\">{}</td><td>{}</td></tr>",
            esc(p), esc(k), &sha[..12], esc(f)
        )?;
    }
    html.push_str("</table></div></main></body></html>");

    std::fs::write(out, html).with_context(|| format!("writing {}", out.display()))?;
    println!("report: {} ({} items)", out.display(), items);
    Ok(())
}
