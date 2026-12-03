import { useEffect, useState } from "react";
import { Card, Cascader, Form, Select, message } from "antd";
import { DEFAULT_JOB51_FILTER_CONFIG, type Job51FilterConfig } from "../../types/app-config";

type CatalogNode = { code: string; label: string; children?: CatalogNode[] };
type CatalogItem = { code: string; label: string };
type Job51CatalogData = {
  salary: CatalogItem[];
  functions: CatalogNode[];
  company_size: CatalogItem[];
};
type Option = { value: string; label: string; disableCheckbox: boolean; children?: Option[] };

interface PreparedJob51Catalog {
  salaryOptions: Array<{ value: string; label: string }>;
  companySizeOptions: Array<{ value: string; label: string }>;
  functionOptions: Option[];
  pathByCode: Map<string, string[]>;
}

function buildPreparedCatalog(raw: Job51CatalogData): PreparedJob51Catalog {
  const pathByCode = new Map<string, string[]>();
  const optionsFor = (nodes: CatalogNode[], parent: string[] = []): Option[] =>
    nodes.map((node) => {
      const path = [...parent, node.code];
      if (!node.children?.length) pathByCode.set(node.code, path);
      return {
        value: node.code,
        label: node.label,
        disableCheckbox: Boolean(node.children?.length),
        ...(node.children?.length ? { children: optionsFor(node.children, path) } : {}),
      };
    });
  const selectOptions = (items: CatalogItem[]) =>
    items.map((row) => ({ value: row.code, label: row.label }));
  return {
    salaryOptions: selectOptions(raw.salary),
    companySizeOptions: selectOptions(raw.company_size),
    functionOptions: optionsFor(raw.functions),
    pathByCode,
  };
}

let cachedCatalog: PreparedJob51Catalog | null = null;
let catalogPromise: Promise<PreparedJob51Catalog> | null = null;

function loadJob51Catalog(): Promise<PreparedJob51Catalog> {
  if (cachedCatalog) return Promise.resolve(cachedCatalog);
  if (!catalogPromise) {
    catalogPromise = import("../../assets/resource/job51.json")
      .then((mod) => {
        const prepared = buildPreparedCatalog(mod.default as Job51CatalogData);
        cachedCatalog = prepared;
        return prepared;
      })
      .catch((error) => {
        catalogPromise = null;
        throw error;
      });
  }
  return catalogPromise;
}

const JOB51_ISSUEDATE_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "不限" },
  { value: "0", label: "近 24 小时" },
  { value: "1", label: "近 3 天" },
  { value: "2", label: "近 1 周" },
  { value: "3", label: "近 1 个月" },
];

export default function Job51FilterSection({ value, onChange }: {
  value?: Job51FilterConfig;
  onChange: (next: Job51FilterConfig) => void;
}) {
  const [catalog, setCatalog] = useState<PreparedJob51Catalog | null>(cachedCatalog);
  const [messageApi, messageContextHolder] = message.useMessage();

  useEffect(() => {
    if (catalog) return;
    let cancelled = false;
    void loadJob51Catalog()
      .then((prepared) => {
        if (!cancelled) setCatalog(prepared);
      })
      .catch((error) => {
        console.warn("加载 51job 筛选字典失败", error);
      });
    return () => {
      cancelled = true;
    };
  }, [catalog]);

  const config = { ...DEFAULT_JOB51_FILTER_CONFIG, ...value };
  const loading = catalog === null;
  const pathByCode = catalog?.pathByCode;

  return <Card size="small" className="mt-4" title="51job 专属筛选">
    {messageContextHolder}
    <Form.Item label="51job 月薪范围">
      <Select aria-label="51job 月薪范围" mode="multiple" allowClear loading={loading} placeholder="全部月薪范围"
        value={config.salary} options={catalog?.salaryOptions ?? []}
        onChange={salary => onChange({ ...config, salary })} />
    </Form.Item>
    <Form.Item label="51job 工作职能" extra="最多选择 5 个具体职能">
      <Cascader aria-label="51job 工作职能" multiple allowClear disabled={loading} options={catalog?.functionOptions ?? []}
        value={pathByCode ? config.functions.map(code => pathByCode.get(code)).filter((path): path is string[] => Boolean(path)) : []}
        placeholder="全部工作职能" maxTagCount="responsive"
        showSearch={{ filter: (input, path) => path.some(node => String(node.label).toLowerCase().includes(input.toLowerCase())) }}
        onChange={paths => {
          if (!pathByCode) return;
          const functions = [...new Set(paths.map(path => String(path[path.length - 1])).filter(code => pathByCode.has(code)))];
          if (functions.length > 5) { void messageApi.warning("51job 最多选择 5 个工作职能"); return; }
          onChange({ ...config, functions });
        }} />
    </Form.Item>
    <Form.Item label="51job 公司规模">
      <Select aria-label="51job 公司规模" mode="multiple" allowClear loading={loading} placeholder="全部公司规模"
        value={config.company_size} options={catalog?.companySizeOptions ?? []}
        onChange={company_size => onChange({ ...config, company_size })} />
    </Form.Item>
    <Form.Item label="发布时间" className="mb-0!">
      <Select
        aria-label="发布时间"
        value={config.issuedate ?? ""}
        options={JOB51_ISSUEDATE_OPTIONS}
        onChange={(issuedate) => onChange({ ...config, issuedate: issuedate || null })}
      />
    </Form.Item>
  </Card>;
}
