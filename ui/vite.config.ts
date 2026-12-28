import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

// In dev, Vite serves the page on :5173 and passes API calls on to a running
// connector. In production the built files are inside the connector itself.
export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      '/api': { target: 'https://localhost:8085', secure: false },
    },
  },
  test: {
    environment: 'node',
  },
})
