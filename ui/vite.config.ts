import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  build: { target: "safari15" },
  server: { port: 5199, strictPort: true },
});
