use crate::config::{AppRuntimeConfig, JobFilterConfig, MatchTarget, RuleMode};
use crate::rpa::common::RpaJob;
use crate::utils::salary::{parse_salary, SalaryUnit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterDecision {
    pub matched: bool,
    pub reason: String,
}

impl FilterDecision {
    fn accept(reason: impl Into<String>) -> Self {
        Self {
            matched: true,
            reason: reason.into(),
        }
    }

    fn reject(reason: impl Into<String>) -> Self {
        Self {
            matched: false,
            reason: reason.into(),
        }
    }
}

fn normalized(value: &str) -> String {
    value.trim().to_lowercase()
}

fn to_halfwidth_lowercase(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|ch| match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            other => other,
        })
        .collect::<String>()
        .to_lowercase()
}

fn strip_bracketed_groups(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut round_depth = 0usize;
    let mut square_depth = 0usize;
    let mut cjk_depth = 0usize;
    for ch in value.chars() {
        match ch {
            '(' => round_depth += 1,
            ')' => {
                if round_depth > 0 {
                    round_depth -= 1;
                }
            }
            '[' => square_depth += 1,
            ']' => {
                if square_depth > 0 {
                    square_depth -= 1;
                }
            }
            '【' => cjk_depth += 1,
            '】' => {
                if cjk_depth > 0 {
                    cjk_depth -= 1;
                }
            }
            _ => {
                if round_depth == 0 && square_depth == 0 && cjk_depth == 0 {
                    out.push(ch);
                }
            }
        }
    }
    out
}

fn keep_alnum(value: &str) -> String {
    value.chars().filter(|ch| ch.is_alphanumeric()).collect()
}

const REGION_PREFIXES: &[&str] = &[
    "北京市", "上海市", "深圳市", "广州市", "杭州市", "成都市", "南京市", "武汉市", "苏州市",
    "西安市", "天津市", "重庆市", "厦门市", "合肥市", "长沙市", "郑州市", "青岛市", "大连市",
    "宁波市", "无锡市", "珠海市", "东莞市", "佛山市", "浙江省", "广东省", "江苏省", "四川省",
    "湖北省", "陕西省", "山东省", "福建省", "湖南省", "河南省", "安徽省", "辽宁省", "河北省",
    "北京", "上海", "深圳", "广州", "杭州", "成都", "南京", "武汉", "苏州", "西安", "天津",
    "重庆", "厦门", "合肥", "长沙", "郑州", "青岛", "大连", "宁波", "无锡", "珠海", "东莞",
    "佛山", "浙江", "广东", "江苏", "四川", "湖北", "陕西", "山东", "福建", "湖南", "河南",
    "安徽", "辽宁", "河北",
];

const GENERIC_COMPANY_CORES: &[&str] = &[
    "银行", "大学", "学院", "科技", "软件", "集团", "技术", "公司", "网络", "信息", "数字",
    "电子", "控股", "实业", "咨询", "医院", "地铁", "航空", "证券", "保险", "汽车", "传媒",
    "电力", "能源", "移动", "电信", "联通", "邮政", "通信", "研究院", "研究所", "中心", "服务",
    "管理", "文化", "教育", "医疗", "金融", "投资", "资本", "贸易", "商贸", "物流", "建设",
    "工程", "建筑", "置业", "地产", "物业", "医药", "生物", "化工", "材料", "制造", "机械",
    "精密", "智能", "数据", "互联网", "电子商务", "电商",
];

const CHINESE_COMPANY_SUFFIXES: &[&str] = &[
    "集团股份有限公司",
    "集团有限公司",
    "股份有限公司",
    "有限责任公司",
    "计算机系统",
    "计算机技术",
    "计算机科技",
    "信息技术",
    "网络技术",
    "网络科技",
    "信息科技",
    "数字科技",
    "电子科技",
    "软件技术",
    "软件科技",
    "研发中心",
    "有限公司",
    "分公司",
    "集团",
    "软件",
    "科技",
    "技术",
    "控股",
    "实业",
    "咨询",
    "中国",
];

const ENGLISH_COMPANY_SUFFIXES: &[&str] = &[
    "company limited",
    "co., limited",
    "co.,limited",
    "co. limited",
    "co., ltd.",
    "co.,ltd.",
    "co. ltd.",
    "co., ltd",
    "co.,ltd",
    "co. ltd",
    "pte. ltd.",
    "pte ltd",
    "corporation",
    "incorporated",
    "limited",
    "l.l.c.",
    "corp.",
    "corp",
    "ltd.",
    "ltd",
    "inc.",
    "inc",
    "llc",
    "plc",
    "gmbh",
];

fn is_bare_region(value: &str) -> bool {
    value == "中国" || REGION_PREFIXES.contains(&value)
}

fn strip_english_company_suffixes(input: &str) -> String {
    let mut cur = input.trim().to_string();
    loop {
        let trimmed = cur
            .trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | '-' | '·'));
        let mut stripped = None;
        for suffix in ENGLISH_COMPANY_SUFFIXES {
            if let Some(prefix) = trimmed.strip_suffix(suffix) {
                let boundary_ok = prefix.chars().last().is_some_and(|ch| {
                    ch.is_whitespace()
                        || !ch.is_ascii()
                        || matches!(ch, ',' | '.' | ';' | '-' | '_' | '/' | '&' | '·')
                });
                if !boundary_ok {
                    continue;
                }
                let stem = prefix.trim_end_matches(|ch: char| {
                    ch.is_whitespace() || matches!(ch, ',' | '.' | ';' | '-' | '_' | '/' | '·')
                });
                if keep_alnum(stem).chars().count() >= 2 {
                    stripped = Some(stem.to_string());
                    break;
                }
            }
        }
        match stripped {
            Some(next) if next != cur => cur = next,
            _ => return cur,
        }
    }
}

fn strip_chinese_company_suffixes(input: &str) -> String {
    let mut cur = input.to_string();
    loop {
        let mut changed = false;
        for suffix in CHINESE_COMPANY_SUFFIXES {
            if let Some(stem) = cur.strip_suffix(suffix) {
                if stem.chars().count() >= 2 && !is_bare_region(stem) {
                    let mut next = stem.to_string();
                    if matches!(*suffix, "分公司" | "研发中心") {
                        for region in REGION_PREFIXES {
                            if let Some(core) = next.strip_suffix(region) {
                                if core.chars().count() >= 2 && !is_bare_region(core) {
                                    next = core.to_string();
                                    break;
                                }
                            }
                        }
                    }
                    cur = next;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return cur;
        }
    }
}

fn strip_region_prefixes(input: &str) -> String {
    let mut cur = input.to_string();
    loop {
        let mut changed = false;
        for prefix in REGION_PREFIXES {
            if let Some(rest) = cur.strip_prefix(prefix) {
                let rest_core = strip_chinese_company_suffixes(rest);
                if rest.chars().count() >= 2
                    && !is_bare_region(rest)
                    && !GENERIC_COMPANY_CORES.contains(&rest)
                    && rest_core.chars().count() >= 2
                    && !is_bare_region(&rest_core)
                    && !GENERIC_COMPANY_CORES.contains(&rest_core.as_str())
                {
                    cur = rest.to_string();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return cur;
        }
    }
}

fn is_placeholder_company_name(halfwidth_lower: &str) -> bool {
    let compact: String = halfwidth_lower
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    matches!(
        compact.as_str(),
        "未知公司"
            | "未知"
            | "unknown"
            | "n/a"
            | "暂无"
            | "-"
            | "boss会话"
            | "猎聘会话"
            | "前程无忧会话"
    )
}

/// 标准化公司法定实体名称，用于跨平台实体去重、同公司冷却与统计聚合。
pub fn normalize_company_name(name: &str) -> String {
    let base = to_halfwidth_lowercase(name);
    if base.is_empty() || is_placeholder_company_name(&base) {
        return String::new();
    }

    let without_brackets = strip_bracketed_groups(&base);
    let working = if keep_alnum(&without_brackets).chars().count() >= 2 {
        without_brackets
    } else {
        base.clone()
    };

    let without_en = strip_english_company_suffixes(&working);
    let compact = keep_alnum(&without_en);
    if compact.is_empty() {
        return keep_alnum(&base);
    }

    let after_suffix = strip_chinese_company_suffixes(&compact);
    let after_prefix = strip_region_prefixes(&after_suffix);
    strip_chinese_company_suffixes(&after_prefix)
}

const TITLE_TRAILING_TAGS: &[&str] = &[
    "北京市", "上海市", "深圳市", "广州市", "杭州市", "成都市", "南京市", "武汉市", "苏州市",
    "西安市", "天津市", "重庆市", "厦门市", "合肥市", "长沙市", "郑州市", "青岛市", "大连市",
    "宁波市", "无锡市", "珠海市", "东莞市", "佛山市", "北京", "上海", "深圳", "广州", "杭州",
    "成都", "南京", "武汉", "苏州", "西安", "天津", "重庆", "厦门", "合肥", "长沙", "郑州",
    "青岛", "大连", "宁波", "无锡", "珠海", "东莞", "佛山", "全国", "海外", "远程", "居家",
    "wfh", "急招", "急聘", "双休", "高薪", "内推", "直招", "校招", "社招", "实习", "全职",
    "外派", "热招", "诚聘", "高薪诚聘",
];

fn keep_title_chars(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric() || matches!(ch, '+' | '#'))
        .collect()
}

/// 标准化岗位标题，去除括号备注、尾部城市/急招标签、空白与标点，供跨平台同岗去重使用。
pub fn normalize_job_title(title: &str) -> String {
    let base = to_halfwidth_lowercase(title);
    if base.is_empty() {
        return String::new();
    }

    let without_brackets = strip_bracketed_groups(&base);
    let mut working = if keep_title_chars(&without_brackets).chars().count() >= 2 {
        without_brackets
    } else {
        base.clone()
    };

    loop {
        let trimmed = working.trim_end();
        let mut stripped = None;
        for tag in TITLE_TRAILING_TAGS {
            if let Some(before_tag) = trimmed.strip_suffix(tag) {
                let before_ws = before_tag.trim_end();
                if let Some(sep) = before_ws.chars().last() {
                    if matches!(sep, '-' | '—' | '–' | '|' | '·' | '/' | '_') {
                        let prefix = before_ws[..before_ws.len() - sep.len_utf8()].trim_end();
                        if keep_title_chars(prefix).chars().count() >= 2 {
                            stripped = Some(prefix.to_string());
                            break;
                        }
                    }
                }
            }
        }
        match stripped {
            Some(next) if next != working => working = next,
            _ => break,
        }
    }

    let cleaned = keep_title_chars(&working);
    if cleaned.is_empty() {
        keep_title_chars(&base)
    } else {
        cleaned
    }
}

fn extract_quoted_rule(reason: &str) -> Option<String> {
    for (open, close) in [('“', '”'), ('「', '」'), ('"', '"')] {
        if let Some(start) = reason.find(open) {
            let after = &reason[start + open.len_utf8()..];
            if let Some(end) = after.find(close) {
                let extracted = after[..end].trim();
                if !extracted.is_empty() {
                    return Some(extracted.to_string());
                }
            }
        }
    }
    None
}

/// 将规则引擎输出的拒绝原因归类到决策审计类别，并提取命中的规则或关键词。
pub fn classify_filter_reason(reason: &str) -> (&'static str, Option<String>) {
    if reason.contains("全局屏蔽名单") || reason.contains("公司名称命中排除关键词") {
        return ("blacklist", extract_quoted_rule(reason));
    }
    if reason.contains("命中外包/派遣特征") {
        return ("outsourcing", extract_quoted_rule(reason));
    }
    if reason.contains("薪资")
        || reason.contains("面议")
        || reason.contains("月薪")
        || reason.contains("日薪")
        || reason.contains("时薪")
    {
        return ("salary", None);
    }
    if reason.contains("已建联") && reason.contains("上限") {
        return ("company_cap", None);
    }
    if reason.contains("关键词") || reason.contains("拒绝规则") || reason.contains("接受规则") {
        return ("keyword", extract_quoted_rule(reason));
    }
    if reason.contains("外包") || reason.contains("派遣") {
        return ("outsourcing", extract_quoted_rule(reason));
    }
    ("other", None)
}

/// 检查同公司建联上限。`max_per_company == 0` 表示不限制。
pub fn company_greet_limit_reason(
    company_name: &str,
    existing_count: u32,
    max_per_company: u32,
) -> Option<String> {
    if max_per_company == 0 || normalize_company_name(company_name).is_empty() {
        return None;
    }
    if existing_count >= max_per_company {
        return Some(format!(
            "同一公司「{}」已建联 {} 个岗位（上限 {}），跳过避免重复骚扰",
            company_name.trim(),
            existing_count,
            max_per_company
        ));
    }
    None
}

fn configured_keywords(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| normalized(value))
        .filter(|value| !value.is_empty())
        .collect()
}

fn first_keyword_match(text: &str, keywords: &[String]) -> Option<String> {
    let text = normalized(text);
    configured_keywords(keywords)
        .into_iter()
        .find(|keyword| text.contains(keyword))
}

const DEFAULT_OUTSOURCING_COMPANIES: &[&str] = &[
    "软通动力",
    "中软国际",
    "博彦科技",
    "法本信息",
    "文思海辉",
    "东软",
    "润和软件",
    "诚迈科技",
    "外企德科",
    "科锐国际",
    "亿达信息",
    "微创软件",
    "易思博",
    "信必优",
    "神州信息",
    "德科",
];

const DEFAULT_OUTSOURCING_PHRASES: &[&str] = &[
    "劳务派遣",
    "人力外包",
    "项目外包",
    "软件外包",
    "技术外包",
    "驻场开发",
    "驻场工程师",
    "驻场外包",
    "外派驻场",
    "华为od",
    "od岗",
    "od招聘",
    "外包岗位",
    "外包编",
    "第三方派遣",
    "甲方驻场",
    "外包",
    "驻场",
    "外派",
];

const OUTSOURCING_NEGATION_PREFIXES: &[&str] = &[
    "不接受", "不是", "并非", "绝非", "无需", "无须", "不用", "不要", "不做", "不招", "不含",
    "没有", "非", "不", "无",
];

/// 按长度降序排列的可否定目标，保证「非华为od」先于「od」、「非劳务派遣」先于「派遣」被屏蔽。
const OUTSOURCING_NEGATION_MASK_TARGETS: &[&str] = &[
    "驻场工程师",
    "第三方派遣",
    "华为 od",
    "劳务派遣",
    "人力外包",
    "项目外包",
    "软件外包",
    "技术外包",
    "驻场开发",
    "驻场外包",
    "外派驻场",
    "外包岗位",
    "甲方驻场",
    "华为od",
    "od招聘",
    "外包编",
    "od岗",
    "外包",
    "驻场",
    "外派",
    "派遣",
    "od",
];

fn normalize_outsourcing_text(value: &str) -> String {
    let lower = to_halfwidth_lowercase(value);
    let mut out = String::with_capacity(lower.len());
    let mut prev_space = false;
    for ch in lower.chars() {
        if matches!(ch, ' ' | '\t') {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn outsourcing_term_boundaries_ok(haystack: &str, start: usize, end: usize, term: &str) -> bool {
    let leading_ascii_alnum = term
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric())
        .count();
    if leading_ascii_alnum > 0
        && leading_ascii_alnum <= 3
        && haystack[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
    {
        return false;
    }

    let trailing_ascii_alnum = term
        .chars()
        .rev()
        .take_while(|ch| ch.is_ascii_alphanumeric())
        .count();
    if trailing_ascii_alnum > 0
        && trailing_ascii_alnum <= 3
        && haystack[end..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
    {
        return false;
    }

    true
}

fn has_negation_prefix(before: &str) -> bool {
    let trimmed = before.trim_end_matches([' ', '\t']);
    OUTSOURCING_NEGATION_PREFIXES
        .iter()
        .any(|prefix| trimmed.ends_with(prefix))
}

fn mask_negated_term(haystack: &str, term: &str) -> String {
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0usize;
    while let Some(rel) = haystack[cursor..].find(term) {
        let start = cursor + rel;
        let end = start + term.len();
        if outsourcing_term_boundaries_ok(haystack, start, end, term)
            && has_negation_prefix(&haystack[..start])
        {
            out.push_str(&haystack[cursor..start]);
            out.push(' ');
        } else {
            out.push_str(&haystack[cursor..end]);
        }
        cursor = end;
    }
    out.push_str(&haystack[cursor..]);
    out
}

fn mask_negated_outsourcing_mentions(normalized_text: &str) -> String {
    let mut masked = normalized_text.to_string();
    for target in OUTSOURCING_NEGATION_MASK_TARGETS {
        if masked.contains(target) {
            masked = mask_negated_term(&masked, target);
        }
    }
    masked
}

fn contains_outsourcing_term(haystack: &str, term: &str) -> bool {
    if term.is_empty() {
        return false;
    }
    let mut cursor = 0usize;
    while let Some(rel) = haystack[cursor..].find(term) {
        let start = cursor + rel;
        let end = start + term.len();
        if outsourcing_term_boundaries_ok(haystack, start, end, term)
            && !has_negation_prefix(&haystack[..start])
        {
            return true;
        }
        cursor = end;
    }
    false
}

/// 零 LLM 确定性外包 / 劳务派遣 / OD / 驻场识别器。
///
/// 支持在列表卡片阶段（仅传 `title` / `company_name`）做零点击前置拦截，
/// 也可在拉取详情后把清洗后的 JD 传入以捕获仅在正文披露的外包/OD 岗位。
pub fn outsourcing_filter_reason(
    title: &str,
    company_name: &str,
    detail: &str,
    config: &JobFilterConfig,
) -> Option<String> {
    if !config.exclude_outsourcing_jobs {
        return None;
    }

    let custom_terms: Vec<(&str, String)> = config
        .outsourcing_keywords
        .iter()
        .map(|raw| raw.trim())
        .filter(|trimmed| !trimmed.is_empty())
        .map(|trimmed| (trimmed, normalize_outsourcing_text(trimmed)))
        .filter(|(_, norm)| !norm.is_empty())
        .collect();

    let company_norm = normalize_outsourcing_text(company_name);
    if !company_norm.is_empty() {
        let company_masked = mask_negated_outsourcing_mentions(&company_norm);
        for company in DEFAULT_OUTSOURCING_COMPANIES {
            if contains_outsourcing_term(&company_masked, company) {
                return Some(format!("命中外包/派遣特征“{company}”"));
            }
        }
        for phrase in DEFAULT_OUTSOURCING_PHRASES {
            if contains_outsourcing_term(&company_masked, phrase) {
                return Some(format!("命中外包/派遣特征“{phrase}”"));
            }
        }
        for (display, norm) in &custom_terms {
            if contains_outsourcing_term(&company_masked, norm) {
                return Some(format!("命中外包/派遣特征“{display}”"));
            }
        }
    }

    let match_text_field = |raw: &str| -> Option<String> {
        if raw.trim().is_empty() {
            return None;
        }
        let masked = mask_negated_outsourcing_mentions(&normalize_outsourcing_text(raw));
        for phrase in DEFAULT_OUTSOURCING_PHRASES {
            if contains_outsourcing_term(&masked, phrase) {
                return Some(format!("命中外包/派遣特征“{phrase}”"));
            }
        }
        if contains_outsourcing_term(&masked, "od") {
            return Some("命中外包/派遣特征“OD”".to_string());
        }
        for (display, norm) in &custom_terms {
            if contains_outsourcing_term(&masked, norm) {
                return Some(format!("命中外包/派遣特征“{display}”"));
            }
        }
        None
    };

    if let Some(reason) = match_text_field(title) {
        return Some(reason);
    }
    if let Some(reason) = match_text_field(detail) {
        return Some(reason);
    }

    None
}

/// 全局公司屏蔽名单检查（跨求职方案、跨平台强制生效，优先级高于单方案筛选规则）。
pub fn global_company_blacklist_reason(
    company_name: &str,
    global_blacklist: &[String],
) -> Option<String> {
    first_keyword_match(company_name, global_blacklist)
        .map(|keyword| format!("公司名称命中全局屏蔽名单“{keyword}”"))
}

/// 真实薪资现实过滤：在零 LLM 成本、甚至未点击详情卡片前拦截低薪/面议/宽跨度虚标岗。
pub fn salary_filter_reason(salary_text: &str, config: &JobFilterConfig) -> Option<String> {
    let wants_min = config.min_salary_k.filter(|value| *value > 0);
    let wants_span = config
        .max_salary_span_ratio
        .filter(|ratio| ratio.is_finite() && *ratio >= 1.2);
    if wants_min.is_none() && wants_span.is_none() && !config.exclude_negotiable {
        return None;
    }

    let Some(parsed) = parse_salary(salary_text) else {
        return None;
    };

    if parsed.unit == SalaryUnit::Negotiable {
        if config.exclude_negotiable {
            return Some("薪资为「面议」，已按配置跳过".to_string());
        }
        return None;
    }

    if let Some(min_k) = wants_min {
        match parsed.unit {
            SalaryUnit::MonthlyK => {
                if parsed.max + 0.01 < min_k as f32 {
                    return Some(format!(
                        "岗位薪资（{}）最高未达期望月薪 {}K",
                        salary_text.trim(),
                        min_k
                    ));
                }
            }
            SalaryUnit::DailyYuan | SalaryUnit::HourlyYuan => {
                return Some(format!(
                    "岗位为日薪/时薪（{}），与期望月薪 {}K 不匹配",
                    salary_text.trim(),
                    min_k
                ));
            }
            SalaryUnit::Negotiable => {}
        }
    }

    if let Some(max_ratio) = wants_span {
        if parsed.unit == SalaryUnit::MonthlyK {
            if let Some(ratio) = parsed.span_ratio() {
                if ratio > max_ratio + 0.01 {
                    return Some(format!(
                        "薪资跨度过大（{}，倍数 {:.1}x > {:.1}x），疑似虚标",
                        salary_text.trim(),
                        ratio,
                        max_ratio
                    ));
                }
            }
        }
    }

    None
}

/// 零点击前置过滤（附带全局公司屏蔽名单）：优先校验全局黑名单，再执行单方案前置规则。
pub fn pre_filter_decision_with_global(
    title: &str,
    company_name: &str,
    salary: &str,
    config: &JobFilterConfig,
    global_blacklist: &[String],
) -> FilterDecision {
    if let Some(reason) = global_company_blacklist_reason(company_name, global_blacklist) {
        return FilterDecision::reject(reason);
    }
    pre_filter_decision(title, company_name, salary, config)
}

/// 零点击前置过滤：仅依赖列表卡片上已有的标题、公司名、薪资做确定性过滤。
///
/// 放在点击岗位卡片拉取详情之前调用，可直接砍掉 60%~85% 无效详情页请求，
/// 显著降低 BOSS 详情高频浏览风控风险。
pub fn pre_filter_decision(
    title: &str,
    company_name: &str,
    salary: &str,
    config: &JobFilterConfig,
) -> FilterDecision {
    if let Some(keyword) = first_keyword_match(title, &config.exclude_keywords) {
        return FilterDecision::reject(format!("岗位标题命中排除关键词“{keyword}”"));
    }

    if let Some(keyword) = first_keyword_match(company_name, &config.company_exclude_keywords) {
        return FilterDecision::reject(format!("公司名称命中排除关键词“{keyword}”"));
    }

    let title_keywords = configured_keywords(&config.keywords);
    if !title_keywords.is_empty()
        && !title_keywords
            .iter()
            .any(|keyword| normalized(title).contains(keyword))
    {
        return FilterDecision::reject("岗位标题未命中任何包含关键词");
    }

    let company_keywords = configured_keywords(&config.company_keywords);
    if !company_keywords.is_empty()
        && !company_keywords
            .iter()
            .any(|keyword| normalized(company_name).contains(keyword))
    {
        return FilterDecision::reject("公司名称未命中任何包含公司关键词");
    }

    if let Some(reason) = outsourcing_filter_reason(title, company_name, "", config) {
        return FilterDecision::reject(reason);
    }

    if let Some(reason) = salary_filter_reason(salary, config) {
        return FilterDecision::reject(reason);
    }

    // 仅在卡片阶段提前评估针对 Title/Company 的 REJECT 正则规则
    for rule in &config.regex_rules {
        if rule.mode != RuleMode::REJECT || rule.pattern.trim().is_empty() {
            continue;
        }
        let target_text = match rule.target {
            MatchTarget::Title => title,
            MatchTarget::Company => company_name,
            MatchTarget::Description | MatchTarget::All => continue,
        };
        if let Ok(regex) = regex::Regex::new(&rule.pattern) {
            if regex.is_match(target_text) {
                return FilterDecision::reject(format!("命中拒绝规则“{}”", rule.name));
            }
        }
    }

    FilterDecision::accept("通过列表前置筛选")
}

/// 参与匹配的岗位描述。
///
/// 用清洗后的正文而不是抓取原文：反爬注入的随机类名（`.HsDyPBbi{...}`）和
/// 开头粘成一坨的技能标签都会参与 `contains`，让「排除 Java」这类规则
/// 命中一堆不相干的岗位。规则匹配的应该是人看到的那份文本
fn description_text(job: &RpaJob) -> String {
    crate::job_description::clean_text(&job.detail, job.platform.as_str())
}

fn regex_target_text(job: &RpaJob, target: &MatchTarget) -> String {
    match target {
        MatchTarget::Title => job.title.clone(),
        MatchTarget::Company => job.company_name.clone(),
        MatchTarget::Description => description_text(job),
        MatchTarget::All => format!(
            "{}\n{}\n{}",
            job.title,
            job.company_name,
            description_text(job)
        ),
    }
}

pub fn filter_decision(job: &RpaJob, config: &AppRuntimeConfig) -> FilterDecision {
    if let Some(reason) =
        global_company_blacklist_reason(&job.company_name, &config.global_company_blacklist)
    {
        return FilterDecision::reject(reason);
    }
    filter_decision_with_config(job, &config.job_filter_config)
}

fn filter_decision_with_config(job: &RpaJob, config: &JobFilterConfig) -> FilterDecision {
    let pre = pre_filter_decision(&job.title, &job.company_name, &job.salary, config);
    if !pre.matched {
        return pre;
    }

    let detail = description_text(job);
    if let Some(reason) = outsourcing_filter_reason(&job.title, &job.company_name, &detail, config)
    {
        return FilterDecision::reject(reason);
    }

    let mut accept_rule_count = 0usize;
    let mut accept_rule_matched = false;
    for rule in &config.regex_rules {
        if rule.pattern.trim().is_empty() {
            continue;
        }
        let Ok(regex) = regex::Regex::new(&rule.pattern) else {
            if rule.mode == RuleMode::ACCEPT {
                accept_rule_count += 1;
            }
            continue;
        };
        let matches = regex.is_match(&regex_target_text(job, &rule.target));
        match rule.mode {
            RuleMode::REJECT if matches => {
                return FilterDecision::reject(format!("命中拒绝规则“{}”", rule.name));
            }
            RuleMode::ACCEPT => {
                accept_rule_count += 1;
                accept_rule_matched |= matches;
            }
            _ => {}
        }
    }

    if accept_rule_count > 0 && !accept_rule_matched {
        return FilterDecision::reject("未命中任何接受规则");
    }

    FilterDecision::accept("通过岗位规则筛选")
}

// 保留现有调用接口。
pub fn filter_verify(job: &RpaJob, config: &AppRuntimeConfig) -> bool {
    filter_decision(job, config).matched
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_app_config, RegexRule};
    use crate::rpa::run_flow::PlatformKind;

    fn job(title: &str, company_name: &str, detail: &str) -> RpaJob {
        RpaJob {
            platform: PlatformKind::Boss,
            platform_job_id: "job-1".to_string(),
            title: title.to_string(),
            company_name: company_name.to_string(),
            detail: detail.to_string(),
            salary: "20-30K".to_string(),
            location: Some("南京".to_string()),
            recruiter_active_time: None,
            detail_url: "https://example.test/job-1".to_string(),
        }
    }

    #[test]
    fn keyword_matching_is_case_insensitive_and_ignores_blank_values() {
        let mut config = default_app_config();
        config.job_filter_config.keywords = vec!["  ".to_string(), "agent".to_string()];

        assert!(filter_verify(
            &job("AI Agent 开发工程师", "示例公司", ""),
            &config
        ));
        assert!(!filter_verify(&job("AI 产品经理", "示例公司", ""), &config));
    }

    #[test]
    fn company_include_keywords_are_enforced() {
        let mut config = default_app_config();
        config.job_filter_config.company_keywords = vec!["科技".to_string()];

        assert!(filter_verify(&job("Agent 开发", "示例科技", ""), &config));
        assert!(!filter_verify(&job("Agent 开发", "示例咨询", ""), &config));
    }

    #[test]
    fn any_accept_rule_may_match_but_at_least_one_is_required() {
        let mut config = default_app_config();
        config.job_filter_config.regex_rules = vec![
            RegexRule {
                name: "开发岗位".to_string(),
                pattern: "开发|工程师".to_string(),
                target: MatchTarget::Title,
                mode: RuleMode::ACCEPT,
            },
            RegexRule {
                name: "Agent 技术".to_string(),
                pattern: "Agent|RAG".to_string(),
                target: MatchTarget::Description,
                mode: RuleMode::ACCEPT,
            },
        ];

        assert!(filter_verify(
            &job("后端开发", "示例公司", "普通业务"),
            &config
        ));
        assert!(filter_verify(
            &job("技术顾问", "示例公司", "负责 Agent 平台"),
            &config
        ));
        assert!(!filter_verify(
            &job("产品经理", "示例公司", "负责产品规划"),
            &config
        ));
    }

    #[test]
    fn all_target_combines_title_company_and_description() {
        let mut config = default_app_config();
        config.job_filter_config.regex_rules = vec![RegexRule {
            name: "排除外包".to_string(),
            pattern: "外包".to_string(),
            target: MatchTarget::All,
            mode: RuleMode::REJECT,
        }];

        assert!(!filter_verify(
            &job("Agent 开发", "某外包公司", "负责平台开发"),
            &config
        ));
    }

    #[test]
    fn salary_reality_filter_blocks_underpaid_inflated_and_negotiable_jobs() {
        let mut config = default_app_config();
        config.job_filter_config.min_salary_k = Some(20);
        config.job_filter_config.max_salary_span_ratio = Some(2.0);
        config.job_filter_config.exclude_negotiable = true;

        let mut low = job("后端开发", "示例科技", "");
        low.salary = "12-18K".to_string();
        assert!(!filter_verify(&low, &config));

        let mut inflated = job("后端开发", "示例科技", "");
        inflated.salary = "10-25K".to_string();
        assert!(!filter_verify(&inflated, &config));

        let mut negotiable = job("后端开发", "示例科技", "");
        negotiable.salary = "薪资面议".to_string();
        assert!(!filter_verify(&negotiable, &config));

        let mut intern = job("后端实习", "示例科技", "");
        intern.salary = "200-300元/天".to_string();
        assert!(!filter_verify(&intern, &config));

        let mut good = job("后端开发", "示例科技", "");
        good.salary = "20-35K·14薪".to_string();
        assert!(filter_verify(&good, &config));
    }

    #[test]
    fn pre_filter_catches_title_company_and_salary_without_jd() {
        let mut config = default_app_config();
        config.job_filter_config.company_exclude_keywords = vec!["软通动力".to_string()];
        config.job_filter_config.min_salary_k = Some(18);

        assert!(
            !pre_filter_decision("Rust 工程师", "软通动力信息技术", "20-30K", &config.job_filter_config)
                .matched
        );
        assert!(
            !pre_filter_decision("Rust 工程师", "示例科技", "10-15K", &config.job_filter_config)
                .matched
        );
        assert!(
            pre_filter_decision("Rust 工程师", "示例科技", "20-30K", &config.job_filter_config)
                .matched
        );
    }

    #[test]
    fn company_greet_limit_enforces_cap_when_enabled() {
        assert!(company_greet_limit_reason("示例科技", 5, 0).is_none());
        assert!(company_greet_limit_reason("示例科技", 0, 1).is_none());
        assert!(company_greet_limit_reason("示例科技", 1, 1).is_some());
    }

    #[test]
    fn global_company_blacklist_blocks_across_profiles_even_when_profile_excludes_are_empty() {
        let mut base = default_app_config();
        base.global_company_blacklist = vec!["  ".to_string(), "SoftStone".to_string(), "中软国际".to_string()];
        let mut second = base.job_profiles[0].clone();
        second.id = "alt-profile".to_string();
        second.name = "备用方案".to_string();
        second.job_filter_config.company_exclude_keywords.clear();
        base.job_profiles.push(second);

        let resolved = crate::config::resolve_job_profile(&base, Some("alt-profile")).unwrap();
        assert!(resolved
            .config
            .job_filter_config
            .company_exclude_keywords
            .is_empty());

        let decision = filter_decision(&job("Rust 工程师", "中软国际科技服务", ""), &resolved.config);
        assert!(!decision.matched);
        assert_eq!(decision.reason, "公司名称命中全局屏蔽名单“中软国际”");

        let pre = pre_filter_decision_with_global(
            "Rust 工程师",
            "softstone 信息技术",
            "25-35K",
            &resolved.config.job_filter_config,
            &resolved.config.global_company_blacklist,
        );
        assert!(!pre.matched);
        assert_eq!(pre.reason, "公司名称命中全局屏蔽名单“softstone”");

        let allowed = filter_decision(&job("Rust 工程师", "示例创新科技", ""), &resolved.config);
        assert!(allowed.matched);
    }

    #[test]
    fn canonicalizes_chinese_company_legal_entities_across_platforms() {
        for variant in [
            "字节跳动",
            "字节跳动(上海)",
            "字节跳动（北京）",
            "字节跳动(深圳分公司)",
            "字节跳动（杭州研发中心）",
            "字节跳动[集团]",
            "北京字节跳动科技有限公司",
            "北京字节跳动网络技术有限公司",
            "北京字节跳动科技有限公司上海分公司",
        ] {
            assert_eq!(
                normalize_company_name(variant),
                "字节跳动",
                "failed for {variant}"
            );
        }

        for variant in [
            "腾讯",
            "腾讯科技（深圳）有限公司",
            "深圳市腾讯计算机系统有限公司",
            "腾讯(中国)有限公司",
        ] {
            assert_eq!(
                normalize_company_name(variant),
                "腾讯",
                "failed for {variant}"
            );
        }

        assert_eq!(
            normalize_company_name("阿里巴巴（中国）网络技术有限公司"),
            normalize_company_name("阿里巴巴")
        );
        assert_eq!(normalize_company_name("阿里巴巴（中国）网络技术有限公司"), "阿里巴巴");

        assert_eq!(normalize_company_name("蚂蚁集团"), "蚂蚁");
        assert_eq!(normalize_company_name("蚂蚁科技集团股份有限公司"), "蚂蚁");
    }

    #[test]
    fn preserves_short_english_and_region_anchored_company_names() {
        assert_eq!(normalize_company_name("Google"), "google");
        assert_eq!(normalize_company_name("Google LLC"), "google");
        assert_eq!(normalize_company_name("OpenAI Inc."), "openai");
        assert_eq!(normalize_company_name("Acme Co., Ltd."), "acme");
        assert_eq!(normalize_company_name("Acme Co.,Ltd."), "acme");
        assert_eq!(normalize_company_name("Microsoft Corp."), "microsoft");

        // Region prefix must NOT strip generic core names like 银行 / 大学 / 科技
        assert_eq!(normalize_company_name("北京银行"), "北京银行");
        assert_eq!(normalize_company_name("北京银行股份有限公司"), "北京银行");
        assert_eq!(normalize_company_name("浙江大学"), "浙江大学");
        assert_eq!(normalize_company_name("上海科技有限公司"), "上海科技");

        // Degenerate / short inputs never collapse to empty
        assert_eq!(normalize_company_name("A"), "a");
        assert_eq!(normalize_company_name("(腾讯)"), "腾讯");
        assert_eq!(normalize_company_name("有限公司"), "有限公司");
        assert_eq!(normalize_company_name("   "), "");
    }

    #[test]
    fn placeholder_company_names_normalize_to_empty_and_never_trigger_cap() {
        for placeholder in [
            "未知公司",
            " 未知公司 ",
            "未知",
            "unknown",
            "UNKNOWN",
            "n/a",
            "N/A",
            "暂无",
            "-",
            "BOSS 会话",
            "boss 会话",
            "BOSS会话",
            "boss会话",
            "猎聘会话",
            "前程无忧会话",
        ] {
            assert_eq!(
                normalize_company_name(placeholder),
                "",
                "placeholder `{placeholder}` must normalize to empty string"
            );
            assert!(
                company_greet_limit_reason(placeholder, 10, 1).is_none(),
                "placeholder `{placeholder}` must never trigger company greet cap"
            );
        }
    }

    #[test]
    fn normalizes_job_titles_for_cross_platform_dedup() {
        assert_eq!(
            normalize_job_title("高级Rust开发工程师(上海)"),
            normalize_job_title("高级 Rust 开发工程师")
        );
        assert_eq!(
            normalize_job_title("【高薪】高级Rust开发工程师（双休）-上海"),
            normalize_job_title("高级 Rust 开发工程师")
        );
        assert_eq!(
            normalize_job_title("大模型应用工程师(J11355)"),
            normalize_job_title("大模型应用工程师 - 急招")
        );
        assert_eq!(normalize_job_title("C++开发工程师(急招)"), "c++开发工程师");
        assert_eq!(normalize_job_title("C# 后端开发"), "c#后端开发");
        assert_ne!(
            normalize_job_title("C++开发工程师"),
            normalize_job_title("C开发工程师")
        );
        assert_eq!(normalize_job_title("(急招)"), "急招");
    }

    #[test]
    fn classifies_filter_reasons_for_decision_audit() {
        assert_eq!(
            classify_filter_reason("公司名称命中全局屏蔽名单“中软国际”"),
            ("blacklist", Some("中软国际".to_string()))
        );
        assert_eq!(
            classify_filter_reason("公司名称命中排除关键词“外包”"),
            ("blacklist", Some("外包".to_string()))
        );
        assert_eq!(
            classify_filter_reason("岗位薪资（10-15K）最高未达期望月薪 20K"),
            ("salary", None)
        );
        assert_eq!(
            classify_filter_reason("岗位标题命中排除关键词“销售”"),
            ("keyword", Some("销售".to_string()))
        );
        assert_eq!(
            classify_filter_reason("命中拒绝规则“排除驻场”"),
            ("keyword", Some("排除驻场".to_string()))
        );
        assert_eq!(
            classify_filter_reason("命中外包/派遣特征“软通动力”"),
            ("outsourcing", Some("软通动力".to_string()))
        );
        assert_eq!(
            classify_filter_reason("命中外包/派遣特征“某外包公司”"),
            ("outsourcing", Some("某外包公司".to_string()))
        );
        assert_eq!(
            classify_filter_reason("疑似劳务派遣岗位"),
            ("outsourcing", None)
        );
    }

    #[test]
    fn outsourcing_detector_is_disabled_by_default() {
        let config = default_app_config();
        assert!(!config.job_filter_config.exclude_outsourcing_jobs);
        assert!(outsourcing_filter_reason(
            "华为OD开发工程师",
            "软通动力信息技术",
            "劳务派遣驻场开发",
            &config.job_filter_config,
        )
        .is_none());
        assert!(filter_verify(
            &job("华为OD开发工程师", "软通动力信息技术", "劳务派遣驻场开发"),
            &config,
        ));
    }

    #[test]
    fn outsourcing_detector_catches_company_title_and_hidden_jd_disclosures() {
        let mut config = default_app_config();
        config.job_filter_config.exclude_outsourcing_jobs = true;

        // Zero-click pre-filter: known outsourcing company
        let pre_company = pre_filter_decision(
            "Rust 后端工程师",
            "南京软通动力信息技术有限公司",
            "25-35K",
            &config.job_filter_config,
        );
        assert!(!pre_company.matched);
        assert_eq!(pre_company.reason, "命中外包/派遣特征“软通动力”");
        assert_eq!(
            classify_filter_reason(&pre_company.reason),
            ("outsourcing", Some("软通动力".to_string()))
        );

        // Zero-click pre-filter: title phrase & standalone OD
        for (title, expected_term) in [
            ("华为OD Rust 开发工程师", "华为od"),
            ("高级前端驻场开发", "驻场开发"),
            ("OD工程师", "OD"),
            ("Java (OD)", "OD"),
            ("Go/OD后端", "OD"),
        ] {
            let pre = pre_filter_decision(
                title,
                "星辰自研科技",
                "25-35K",
                &config.job_filter_config,
            );
            assert!(!pre.matched, "title `{title}` should be rejected");
            assert_eq!(
                pre.reason,
                format!("命中外包/派遣特征“{expected_term}”"),
                "unexpected reason for `{title}`"
            );
        }

        // Hidden JD-only outsourcing/OD disclosure passes pre-filter and is caught post-JD
        let hidden_jd = job(
            "后端开发工程师",
            "某互联网科技",
            "负责核心微服务研发。注意：本岗位采用劳务派遣用工模式，与第三方签约。",
        );
        assert!(
            pre_filter_decision(
                &hidden_jd.title,
                &hidden_jd.company_name,
                &hidden_jd.salary,
                &config.job_filter_config,
            )
            .matched
        );
        let post = filter_decision(&hidden_jd, &config);
        assert!(!post.matched);
        assert_eq!(post.reason, "命中外包/派遣特征“劳务派遣”");
        assert_eq!(
            classify_filter_reason(&post.reason),
            ("outsourcing", Some("劳务派遣".to_string()))
        );
    }

    #[test]
    fn outsourcing_detector_respects_negations_and_ascii_word_boundaries() {
        let mut config = default_app_config();
        config.job_filter_config.exclude_outsourcing_jobs = true;

        // Negated outsourcing mentions must pass
        for safe_jd in [
            "甲方直招，正式编制，非外包，五险一金全额缴纳",
            "纯自研团队，不是外包，不外包，无外包",
            "固定办公地点，非驻场，不驻场，非外派",
            "本公司直签，非派遣，非劳务派遣",
            "全职正编，非OD，非华为OD，不是华为 OD",
        ] {
            let candidate = job("高级后端工程师", "星辰自研科技", safe_jd);
            let decision = filter_decision(&candidate, &config);
            assert!(
                decision.matched,
                "negated JD `{safe_jd}` should NOT be rejected (got: {})",
                decision.reason
            );
        }

        // Common English words containing "od" must NOT false-positive
        for safe_title in [
            "Node.js 全栈工程师",
            "AI Model 算法工程师",
            "Low-Code 平台开发",
            "Methodology & Product Architect",
            "Good Architecture & ODM Engineer",
            "Prod岗位研发工程师",
        ] {
            let candidate = job(
                safe_title,
                "星辰自研科技",
                "熟悉 Node.js、Model 训练、Code Review、Good Practice 与 Method 优化",
            );
            let decision = filter_decision(&candidate, &config);
            assert!(
                decision.matched,
                "word-boundary title `{safe_title}` should NOT be rejected (got: {})",
                decision.reason
            );
        }

        // Mixed negated mention + real positive mention in same JD MUST still reject
        let mixed = job(
            "后端工程师",
            "星辰科技",
            "非外包岗位，但需长期甲方驻场办公",
        );
        let mixed_decision = filter_decision(&mixed, &config);
        assert!(!mixed_decision.matched);
        assert_eq!(mixed_decision.reason, "命中外包/派遣特征“甲方驻场”");

        // Newline after "无" must NOT negate outsourcing term on the next line
        let newline_jd = job("后端工程师", "星辰科技", "经验要求：无\n外包岗位急招");
        let newline_decision = filter_decision(&newline_jd, &config);
        assert!(!newline_decision.matched);
        assert_eq!(newline_decision.reason, "命中外包/派遣特征“外包岗位”");
    }

    #[test]
    fn outsourcing_detector_supports_custom_keywords_with_boundary_and_negation_safety() {
        let mut config = default_app_config();
        config.job_filter_config.exclude_outsourcing_jobs = true;
        config.job_filter_config.outsourcing_keywords = vec![
            "BP".to_string(),
            "某人力集团".to_string(),
            "招转培".to_string(),
        ];

        // Custom company match
        let custom_co = filter_decision(&job("后端开发", "上海某人力集团有限公司", "常规研发"), &config);
        assert!(!custom_co.matched);
        assert_eq!(custom_co.reason, "命中外包/派遣特征“某人力集团”");

        // Short ASCII custom term "BP" enforces word boundaries and negation
        assert!(filter_decision(&job("HRBP 专员", "星辰科技", "负责组织发展"), &config).matched);
        assert!(filter_decision(&job("技术支持", "星辰科技", "非BP岗位，正式编制"), &config).matched);
        let bp_hit = filter_decision(&job("研发 BP 工程师", "星辰科技", "负责交付"), &config);
        assert!(!bp_hit.matched);
        assert_eq!(bp_hit.reason, "命中外包/派遣特征“BP”");

        // Custom Chinese keyword respects negation in JD
        assert!(filter_decision(&job("Java 实习", "星辰科技", "校招直聘，非招转培"), &config).matched);
        let train_hit = filter_decision(&job("Java 实习", "星辰科技", "入职前需参加招转培课程"), &config);
        assert!(!train_hit.matched);
        assert_eq!(train_hit.reason, "命中外包/派遣特征“招转培”");
    }

    #[test]
    fn invalid_regex_rule_skips_safely_without_panic() {
        // T2-CF20-02: invalid regex "[unclosed(" does not panic in pre_filter or filter_decision
        let mut config = default_app_config();
        config.job_filter_config.regex_rules = vec![
            RegexRule {
                name: "坏正则拒绝".to_string(),
                pattern: "[unclosed(".to_string(),
                target: MatchTarget::All,
                mode: RuleMode::REJECT,
            },
            RegexRule {
                name: "坏正则接受".to_string(),
                pattern: "[unclosed(".to_string(),
                target: MatchTarget::Title,
                mode: RuleMode::ACCEPT,
            },
        ];

        let candidate = job("Rust 后端工程师", "星辰科技", "负责分布式系统");
        assert!(
            pre_filter_decision(&candidate.title, &candidate.company_name, &candidate.salary, &config.job_filter_config)
                .matched
        );
        // Broken ACCEPT rule increments accept_rule_count without matching, so rejects cleanly without panic
        let decision = filter_decision(&candidate, &config);
        assert!(!decision.matched);
        assert_eq!(decision.reason, "未命中任何接受规则");
    }
}
