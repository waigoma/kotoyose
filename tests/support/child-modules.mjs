import { registerHooks } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';

const web = new URL('../../child-app/src/web/', import.meta.url);
const consoleJs = new URL('../../assets/console/js/', import.meta.url);
const origin = 'http://child.test';
let instance = 0;

registerHooks({
  resolve(specifier, context, nextResolve) {
    const parent = context.parentURL && new URL(context.parentURL);
    const fromChild = parent?.href.startsWith(web.href);
    if (!specifier.startsWith('/js/') && !(fromChild && specifier.startsWith('.'))) {
      return nextResolve(specifier, context);
    }

    const base = fromChild ? origin + '/' + parent.pathname.slice(web.pathname.length) : origin;
    const served = new URL(specifier, base);
    const isConsole = served.pathname.startsWith('/js/console/');
    const url = isConsole
      ? new URL(served.pathname.slice('/js/console/'.length), consoleJs)
      : new URL(served.pathname.slice(1), web);
    if (!isConsole) url.search = served.search || parent?.search || '';
    return { url: url.href, shortCircuit: true };
  },
  load(url, context, nextLoad) {
    if (url.startsWith(web.href) || url.startsWith(consoleJs.href)) {
      return nextLoad(pathToFileURL(fileURLToPath(url)).href, { ...context, format: 'module' });
    }
    return nextLoad(url, context);
  },
});

export async function loadChild() {
  const query = '?test=' + ++instance;
  await import('/js/main.js' + query);
  const nav = await import('/js/nav.js' + query);
  return { ...await import('/js/pages/providers.js' + query), selectPage: nav.selectPage };
}
