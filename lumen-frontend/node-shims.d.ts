// The Node parts vite.config.ts uses, so the build does not need @types/node.
declare module 'node:child_process' {
  export function execSync(command: string, options: { encoding: 'utf8' }): string;
}
declare module 'node:process' {
  export const env: Record<string, string | undefined>;
}
