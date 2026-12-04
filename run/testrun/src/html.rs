//! Self-contained `index.html` for a test run: the same renderer the hub uses, with the report
//! embedded, so a CI artifact or a copied folder opens without a server.
use super::model::Report;

const TEMPLATE: &str = include_str!("../static/report.html");
pub const TESTRUN_CSS: &str = include_str!("../static/testrun.css");
pub const TESTRUN_JS: &str = include_str!("../static/testrun.js");

pub fn render(report: &Report) -> String {
    let data = serde_json::to_string(&serde_json::json!({ "report": report }))
        .unwrap_or_else(|_| "{}".into())
        // `<` only occurs inside JSON strings, where `\u003c` is equivalent; this keeps
        // `</script>` and `<!--` in test output from ending the data block.
        .replace('<', "\\u003c");
    let title = escape_html(&report.title);
    render_single_pass(
        TEMPLATE,
        &[
            ("{{AIRBUG_TITLE}}", &title),
            ("/*{{AIRBUG_CSS}}*/", TESTRUN_CSS),
            ("/*{{AIRBUG_JS}}*/", TESTRUN_JS),
            ("{{AIRBUG_DATA}}", &data),
        ],
    )
}

fn render_single_pass(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out =
        String::with_capacity(template.len() + vars.iter().map(|(_, v)| v.len()).sum::<usize>());
    let mut rest = template;
    while !rest.is_empty() {
        let next = vars
            .iter()
            .filter_map(|&(needle, val)| rest.find(needle).map(|pos| (pos, needle, val)))
            .min_by_key(|&(pos, _, _)| pos);
        match next {
            Some((pos, needle, val)) => {
                out.push_str(&rest[..pos]);
                out.push_str(val);
                rest = &rest[pos + needle.len()..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_data_cannot_close_the_script() {
        let report = Report {
            title: "<b>t</b>".into(),
            build_log: Some("</script><script>alert(1)</script>".into()),
            ..Report::default()
        };
        let html = render(&report);
        assert!(!html.contains("</script><script>alert(1)"));
        assert!(html.contains("&lt;b&gt;t&lt;/b&gt;"));
        assert!(html.contains("AirbugTestRun"));
        assert!(!html.contains("{{AIRBUG_DATA}}"));

        let tricky = Report {
            title: "{{AIRBUG_DATA}} /*{{AIRBUG_JS}}*/".into(),
            build_log: Some("SECRET_PAYLOAD".into()),
            ..Report::default()
        };
        let html2 = render(&tricky);
        assert!(html2.contains("<title>{{AIRBUG_DATA}} /*{{AIRBUG_JS}}*/ · airbug tests</title>"));
        assert!(!html2.contains("<title>{\"report\""));
    }
}
