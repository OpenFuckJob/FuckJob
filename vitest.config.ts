import { fileURLToPath, URL } from "node:url";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    // 默认的 5 秒对 antd 重组件 + userEvent 的交互测试太紧，2-4 核 CI Runner 并发跑
    // 40+ 个 jsdom 文件时极易偶发超时。放宽至 30 秒，消除机器负载抖动
    testTimeout: 30_000,
  },
});
