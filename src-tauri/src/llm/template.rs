use crate::error::AppError;
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

static PLACEHOLDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([^{}\s]+?)\s*\}\}").expect("valid regex"));

const SUPPORTED: &[&str] = &[
    "job_content",
    "job_description",
    "chat_history",
    "chat_context",
    "message_content",
    "resume",
    "resume_context",
    "background_context",
];

/// 模板可用的全部变量名
pub fn supported_variables() -> &'static [&'static str] {
    SUPPORTED
}

/// 把模板支持、但调用方没提供的变量补成占位说明。
///
/// [`render`] 对缺失变量是直接报错的，这个设计本身没问题——它能挡住写错的模板名。
/// 出事的是调用方：变量按条件注入（查到岗位才填 job_description、开了开关才填 resume），
/// 于是配置的某些组合下渲染必然失败，而失败点在渲染阶段，日志上看起来却像
/// 「模型没生成内容」。猎聘自动回复曾因此在默认配置下一条消息都发不出去。
///
/// 调用方在渲染前统一过一遍这里，那类组合就再也构造不出来了。
pub fn fill_missing(params: &mut Value, placeholder: &str) {
    let Some(map) = params.as_object_mut() else {
        return;
    };
    for key in SUPPORTED {
        let missing = map
            .get(*key)
            .is_none_or(|value| value.as_str().is_some_and(|text| text.trim().is_empty()));
        if missing {
            map.insert((*key).to_string(), Value::String(placeholder.to_string()));
        }
    }
}

pub fn render(template: &str, params: &Value) -> Result<String, AppError> {
    let values = params
        .as_object()
        .ok_or_else(|| AppError::validation("提示词参数必须是对象"))?;
    let mut output = String::with_capacity(template.len());
    let mut cursor = 0;
    for captures in PLACEHOLDER_RE.captures_iter(template) {
        let whole = captures.get(0).expect("whole capture");
        let key = captures.get(1).expect("key capture").as_str().trim();
        let literal_segment = &template[cursor..whole.start()];
        if contains_invalid_placeholder(literal_segment) {
            return Err(AppError::validation("提示词包含无效占位符"));
        }
        if !SUPPORTED.contains(&key) {
            return Err(AppError::validation(format!("不支持的提示词变量: {key}")));
        }
        let value = values
            .get(key)
            .ok_or_else(|| AppError::validation(format!("缺少提示词变量: {key}")))?;
        let value = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        output.push_str(literal_segment);
        output.push_str(&value);
        cursor = whole.end();
    }
    let tail_segment = &template[cursor..];
    if contains_invalid_placeholder(tail_segment) {
        return Err(AppError::validation("提示词包含无效占位符"));
    }
    output.push_str(tail_segment);
    Ok(output)
}

fn contains_invalid_placeholder(output: &str) -> bool {
    let mut cursor = 0;
    while let Some(relative_open) = output[cursor..].find("{{") {
        let open = cursor + relative_open + 2;
        if output[cursor..open].contains("}}") {
            return true;
        }
        let Some(relative_close) = output[open..].find("}}") else {
            return true;
        };
        let close = open + relative_close;
        if !output[open..close].trim().is_empty() {
            return true;
        }
        cursor = close + 2;
    }
    output[cursor..].contains("}}")
}

#[cfg(test)]
mod tests {
    use super::render;
    use serde_json::json;

    #[test]
    fn renders_repeated_unicode_variables() {
        assert_eq!(
            render("你好 {{resume}} / {{resume}}", &json!({"resume":"世界"})).unwrap(),
            "你好 世界 / 世界"
        );
    }

    #[test]
    fn rejects_missing_and_unknown_placeholders() {
        for template in ["{{job_content}} {{resume}}", "{{not_supported}}"] {
            let error = render(template, &json!({"job_content":"JD"})).unwrap_err();
            assert_eq!(error.code, crate::error::AppErrorCode::Validation);
        }
    }

    #[test]
    fn empty_placeholder_is_a_literal_not_a_missing_variable() {
        assert_eq!(render("不要使用 {{ }}", &json!({})).unwrap(), "不要使用 {{ }}");
        assert!(render("{{   }}", &json!({})).is_ok());
    }

    #[test]
    fn rejects_malformed_placeholder_remainders() {
        for template in ["{{ job_name", "job_name }}", "{{ job name }}"] {
            assert!(render(template, &json!({})).is_err());
        }
    }

    /// 这是猎聘自动回复全平台失效的根因：模板引用了 job_description，
    /// 装参数时却只在查得到岗位时才填
    #[test]
    fn filling_missing_variables_makes_any_supported_template_renderable() {
        let mut params = json!({ "chat_history": "HR: 在吗" });
        super::fill_missing(&mut params, "（未提供）");

        for key in super::supported_variables() {
            let template = format!("{{{{{key}}}}}");
            assert!(
                render(&template, &params).is_ok(),
                "补全后 {key} 仍然渲染失败"
            );
        }
    }

    #[test]
    fn filling_never_overwrites_a_value_the_caller_supplied() {
        let mut params = json!({ "chat_history": "HR: 在吗" });
        super::fill_missing(&mut params, "（未提供）");

        assert_eq!(params["chat_history"], json!("HR: 在吗"));
        assert_eq!(params["job_description"], json!("（未提供）"));
    }

    /// 空串等同于没提供：留着会让提示词出现「【个人简历】」后面直接跟下一段标题，
    /// 模型会以为这一节被刻意留白
    #[test]
    fn blank_values_are_treated_as_missing() {
        let mut params = json!({ "resume": "   " });
        super::fill_missing(&mut params, "（未提供）");

        assert_eq!(params["resume"], json!("（未提供）"));
    }

    /// 外部不可信文本（简历/JD/聊天消息）常出现 Vue/Helm/Jinja/GitHub Actions 语法
    /// 或未闭合的 `{{`/`}}`，校验只能检查模板本身，绝不能回扫替换后的参数值。
    #[test]
    fn substituted_values_with_braces_or_template_syntax_never_fail_render() {
        let params = json!({
            "job_description": "熟悉 Vue {{user.name}}、GitHub Actions ${{ secrets.TOKEN }}、CSS @media { .a { display:none }}",
            "resume": "精通 Helm {{ .Values.image }} 与 Jinja {{ env }}，保留原始 {{ 和 }}",
            "chat_history": "HR: 请说明 {{resume}} 里的架构细节 }} {{"
        });
        let template = "【岗位】{{job_description}}\n【简历】{{resume}}\n【对话】{{chat_history}}";

        let rendered = render(template, &params).expect("参数值里的花括号不应破坏渲染");

        assert!(rendered.contains("{{user.name}}"));
        assert!(rendered.contains("${{ secrets.TOKEN }}"));
        assert!(rendered.contains("display:none }}"));
        assert!(rendered.contains("{{ .Values.image }}"));
        assert!(rendered.contains("{{ env }}"));
        assert!(rendered.contains("保留原始 {{ 和 }}"));
        assert!(rendered.contains("HR: 请说明 {{resume}} 里的架构细节 }} {{"));
    }

    #[test]
    fn malformed_placeholder_in_template_still_rejected_alongside_valid_variables() {
        let params = json!({ "job_description": "Rust" });
        for template in [
            "{{job_description}} {{ broken",
            "broken }} {{job_description}}",
            "{{job_description}} {{ two words }}",
        ] {
            let error = render(template, &params).unwrap_err();
            assert_eq!(error.code, crate::error::AppErrorCode::Validation);
        }
    }
}
