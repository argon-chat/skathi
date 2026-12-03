import { addBreadcrumb, captureException, defineIntegration } from "@sentry/core";

/** The part of a Vue app this integration touches. */
export interface VueAppLike {
  config: { errorHandler?(error: unknown, instance: unknown, info: string): void };
}

/** The part of a vue-router router this integration touches. */
export interface RouterLike {
  afterEach(guard: (to: { path: string }, from: { path: string }) => unknown): unknown;
}

export interface VueIntegrationOptions {
  app: VueAppLike | VueAppLike[];
  /** Leaves a navigation breadcrumb, from and to, for each route change. */
  router?: RouterLike;
}

function componentName(instance: unknown): string | undefined {
  if (typeof instance !== "object" || instance === null || !("$options" in instance)) return undefined;
  const options: unknown = instance.$options;
  if (typeof options !== "object" || options === null) return undefined;
  const fields = options as Record<string, unknown>;
  for (const key of ["name", "__name"]) {
    const value = fields[key];
    if (typeof value === "string" && value) return value;
  }
  const file = fields["__file"];
  if (typeof file === "string")
    return file
      .split(/[\\/]/)
      .pop()
      ?.replace(/\.vue$/, "");
  return undefined;
}

function install(app: VueAppLike): void {
  const previous = app.config.errorHandler;
  app.config.errorHandler = (error: unknown, instance: unknown, info: string) => {
    const name = componentName(instance);
    captureException(error, {
      mechanism: { handled: previous !== undefined, type: "vue" },
      captureContext: {
        contexts: { vue: { ...(name !== undefined && { componentName: name }), lifecycleHook: info } },
      },
    });
    if (previous) previous(error, instance, info);
    else console.error(error);
  };
}

/** Reports errors from Vue components through `app.config.errorHandler`, keeping the handler the app had. */
export const vueIntegration = defineIntegration((options: VueIntegrationOptions) => ({
  name: "Vue",
  setup() {
    for (const app of Array.isArray(options.app) ? options.app : [options.app]) install(app);
    options.router?.afterEach((to, from) => {
      addBreadcrumb({ category: "navigation", data: { from: from.path, to: to.path } });
    });
  },
}));
