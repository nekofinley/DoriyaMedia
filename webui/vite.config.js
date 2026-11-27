import { defineConfig, loadEnv } from 'vite'
import vue from '@vitejs/plugin-vue'
import { resolveBuildLayout } from './src/platform/contract.js'

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), '')
  const layout = resolveBuildLayout(env.VITE_APP_PLATFORM)

  return {
    base: layout.base,
    plugins: [vue()],
    server: {
      port: 5166,
      proxy: {
        '/api': {
          target: 'http://127.0.0.1:5666',
          changeOrigin: true,
        },
      },
    },
    build: {
      outDir: layout.outDir,
      emptyOutDir: true,
      chunkSizeWarningLimit: 1200,
    },
    test: {
      environment: 'node',
      include: ['tests/**/*.test.js'],
    },
  }
})
