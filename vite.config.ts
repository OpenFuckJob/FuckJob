import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          const normalized = id.replace(/\\/g, "/");
          if (normalized.endsWith("/src/assets/resource/site.json")) {
            return "city-data";
          }
          const pkg = normalized.match(/.*\/node_modules\/((?:@[^/]+\/)?[^/]+)\//)?.[1];
          if (!pkg) return;
          // Leave antd's top-level barrel unpinned so lazy-only component chunks
          // do not create circular back-edges with vendor-antd.
          if (pkg === "antd" && normalized.endsWith("/antd/es/index.js")) {
            return;
          }
          if (pkg === "react" || pkg === "react-dom" || pkg === "scheduler") {
            return "vendor-react";
          }
          if (
            pkg === "@ant-design/icons" ||
            pkg === "@ant-design/icons-svg" ||
            pkg === "@ant-design/colors" ||
            pkg === "@ant-design/fast-color" ||
            pkg === "@rc-component/util" ||
            pkg === "clsx"
          ) {
            return "vendor-antd-icons";
          }
          // Lazy-only: DatePicker / rc-picker / dayjs (used only in job-data)
          if (
            pkg === "dayjs" ||
            (pkg === "@rc-component/picker" && !normalized.includes("/locale/")) ||
            (pkg === "antd" &&
              (normalized.includes("/antd/es/date-picker/") ||
                normalized.includes("/antd/es/calendar/") ||
                normalized.includes("/antd/es/time-picker/")) &&
              !normalized.includes("/locale/"))
          ) {
            return "vendor-antd-picker";
          }
          // Lazy-only: Table / Pagination (used only in job-data)
          if (
            pkg === "@rc-component/table" ||
            (pkg === "@rc-component/pagination" && !normalized.includes("/locale/")) ||
            (pkg === "antd" &&
              normalized.includes("/antd/es/table/") &&
              !normalized.includes("TableMeasureRowContext")) ||
            (pkg === "antd" && normalized.includes("/antd/es/pagination/"))
          ) {
            return "vendor-antd-table";
          }
          // Lazy-only: Cascader / Tree (used only in config, onboarding, job-data)
          if (
            pkg === "@rc-component/cascader" ||
            pkg === "@rc-component/tree" ||
            pkg === "@rc-component/tree-select" ||
            (pkg === "antd" &&
              (normalized.includes("/antd/es/cascader/") ||
                normalized.includes("/antd/es/tree/") ||
                normalized.includes("/antd/es/tree-select/")))
          ) {
            return "vendor-antd-cascader";
          }
          // Lazy-only: Form / Menu / Dropdown / Descriptions / Popover / Popconfirm / AutoComplete
          if (
            pkg === "antd" &&
            (normalized.includes("/antd/es/menu/") ||
              normalized.includes("/antd/es/dropdown/") ||
              normalized.includes("/antd/es/descriptions/") ||
              normalized.includes("/antd/es/popover/") ||
              normalized.includes("/antd/es/popconfirm/") ||
              normalized.includes("/antd/es/auto-complete/") ||
              (normalized.includes("/antd/es/form/") &&
                !normalized.includes("/form/context") &&
                !normalized.includes("/form/util") &&
                !normalized.includes("/form/hooks/useForm") &&
                !normalized.includes("/form/hooks/useVariants") &&
                !normalized.includes("/form/validateMessagesContext")))
          ) {
            return "vendor-antd-lazy-ui";
          }
          if (
            pkg === "antd" ||
            pkg.startsWith("@ant-design/") ||
            pkg.startsWith("@rc-component/") ||
            pkg.startsWith("rc-")
          ) {
            return "vendor-antd";
          }
          if (
            pkg === "markdown-it" ||
            pkg === "linkify-it" ||
            pkg === "mdurl" ||
            pkg === "uc.micro" ||
            pkg === "entities" ||
            pkg === "punycode.js"
          ) {
            return "vendor-markdown";
          }
        },
      },
    },
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
