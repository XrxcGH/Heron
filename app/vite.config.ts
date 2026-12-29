import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  root: import.meta.dirname,
  plugins: [react()],
  clearScreen: false,
  // Tauri expects a fixed dev server port and serves the built files from app/dist.
  server: { port: 1430, strictPort: true },
  // The licenses of the npm packages in the page ship with the app.
  build: { target: 'chrome130', emptyOutDir: true, license: { fileName: 'licenses-page.md' } },
});
