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
          const pkg = id
            .replace(/\\/g, "/")
            .match(/.*\/node_modules\/((?:@[^/]+\/)?[^/]+)\//)?.[1];
          if (!pkg) return;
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
