import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  server: {
    port: 1437,
    strictPort: true,
    // The Rust build writes into target/ while the dev server watches. On Windows that
    // makes the watcher fail with EBUSY on a locked build script and takes the whole
    // dev server down with it.
    watch: { ignored: ['**/target/**'] },
  },
  envPrefix: ['VITE_', 'TAURI_'],
  // Safari 15 is the floor: Monterey and Big Sur are the newest macOS most Intel Macs can run,
  // and their WebKit cannot parse ES2022 static blocks (Three.js uses them), which blanked the
  // whole app on those machines. esbuild lowers them for this target.
  build: { target: 'safari15', chunkSizeWarningLimit: 1200 },
})
