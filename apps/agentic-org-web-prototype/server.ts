import v6Page from "./v6.html";
import osPage from "./os.html";

export function servePrototype(port: number, preview = true) {
  return Bun.serve({
    port,
    hostname: preview ? undefined : "127.0.0.1",
    routes: {
      "/": v6Page,
      "/v6": v6Page,
      "/os": osPage,
    },
    development: preview ? { hmr: true, console: true } : false,
  });
}

if (import.meta.main) {
  const server = servePrototype(Number(process.env.PORT ?? 3000));
  console.log(`POC server ready on ${server.url}`);
  console.log(`  v6: ${server.url}v6  (also /)`);
  console.log(`  os: ${server.url}os`);
}
