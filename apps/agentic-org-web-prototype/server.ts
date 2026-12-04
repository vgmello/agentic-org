import v6Page from "./v6.html";
import v7DraftPage from "./v7-draft.html";

export function servePrototype(port: number, preview = true) {
  return Bun.serve({
    port,
    hostname: preview ? undefined : "127.0.0.1",
    routes: {
      "/": v6Page,
      "/v6": v6Page,
      "/v7-draft": v7DraftPage,
    },
    development: preview ? { hmr: true, console: true } : false,
  });
}

if (import.meta.main) {
  const server = servePrototype(Number(process.env.PORT ?? 3000));
  console.log(`POC server ready on ${server.url}`);
  console.log(`  v6: ${server.url}v6  (also /)`);
  console.log(`  v7-draft: ${server.url}v7-draft`);
}
