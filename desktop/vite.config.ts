import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // Views come from local disk in one file. React shows a split one 300 ms late.
  build: { target: ['es2022', 'safari15.4', 'chrome105'], chunkSizeWarningLimit: 800,
    rolldownOptions: { input: ['index.html', 'companion.html'] } },
  // The table of agents lies beside the engine.
  server: { watch: { ignored: ['**/src-tauri/**'] }, fs: { allow: ['..'] } },
})
