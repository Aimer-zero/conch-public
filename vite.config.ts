import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const I18N_VIRTUAL_ZH = "virtual:conch-i18n/zh";
const I18N_VIRTUAL_EN = "virtual:conch-i18n/en";
const I18N_RESOLVED_ZH = "\0" + I18N_VIRTUAL_ZH;
const I18N_RESOLVED_EN = "\0" + I18N_VIRTUAL_EN;

function extractCatalogLocale(filePath: string, locale: "zh" | "en"): Record<string, string> {
  const src = fs.readFileSync(filePath, "utf8");
  const sf = ts.createSourceFile(filePath, src, ts.ScriptTarget.Latest, true);
  const out: Record<string, string> = {};

  const readString = (expr: ts.Expression): string | null => {
    if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) return expr.text;
    if (ts.isParenthesizedExpression(expr)) return readString(expr.expression);
    if (ts.isBinaryExpression(expr) && expr.operatorToken.kind === ts.SyntaxKind.PlusToken) {
      const l = readString(expr.left);
      const r = readString(expr.right);
      return l !== null && r !== null ? l + r : null;
    }
    return null;
  };

  const visit = (node: ts.Node) => {
    if (ts.isPropertyAssignment(node)) {
      const name = ts.isIdentifier(node.name)
        ? node.name.text
        : ts.isStringLiteral(node.name)
          ? node.name.text
          : null;
      if (name === locale && ts.isObjectLiteralExpression(node.initializer)) {
        for (const prop of node.initializer.properties) {
          if (!ts.isPropertyAssignment(prop)) continue;
          const k = ts.isStringLiteral(prop.name)
            ? prop.name.text
            : ts.isIdentifier(prop.name)
              ? prop.name.text
              : null;
          const v = readString(prop.initializer);
          if (k !== null && v !== null) out[k] = v;
        }
        return;
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sf);
  return out;
}

function buildSplitLocaleModule(catalogsDir: string, locale: "zh" | "en"): string {
  const indexSrc = fs.readFileSync(path.join(catalogsDir, "index.ts"), "utf8");
  const imports = [...indexSrc.matchAll(/from\s+"\.\/([A-Za-z0-9_-]+)"/g)].map((m) => m[1]);
  const merged: Record<string, string> = {};
  for (const mod of imports) {
    const file = path.join(catalogsDir, `${mod}.ts`);
    if (fs.existsSync(file)) {
      Object.assign(merged, extractCatalogLocale(file, locale));
    }
  }
  return `export default ${JSON.stringify(merged)};`;
}

function splitI18nCatalogsPlugin(): Plugin {
  const catalogsDir = path.resolve(process.cwd(), "src/lib/i18n/catalogs");
  return {
    name: "conch-split-i18n-catalogs",
    resolveId(id) {
      if (id === I18N_VIRTUAL_ZH) return I18N_RESOLVED_ZH;
      if (id === I18N_VIRTUAL_EN) return I18N_RESOLVED_EN;
      return null;
    },
    load(id) {
      if (id === I18N_RESOLVED_ZH) return buildSplitLocaleModule(catalogsDir, "zh");
      if (id === I18N_RESOLVED_EN) return buildSplitLocaleModule(catalogsDir, "en");
      return null;
    },
    handleHotUpdate({ file, server }) {
      if (file.startsWith(catalogsDir)) {
        for (const resolved of [I18N_RESOLVED_ZH, I18N_RESOLVED_EN]) {
          const mod = server.moduleGraph.getModuleById(resolved);
          if (mod) server.moduleGraph.invalidateModule(mod);
        }
      }
    },
  };
}

export default defineConfig({
  plugins: [splitI18nCatalogsPlugin(), react(), tailwindcss()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: {
    chunkSizeWarningLimit: 650,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "vendor-react",
              test: /node_modules\/(react|react-dom|scheduler|zustand)\//,
              priority: 30,
            },
            { name: "vendor-xterm", test: /node_modules\/@xterm\//, priority: 30 },
            {
              name: "vendor-codemirror-legacy",
              test: /node_modules\/@codemirror\/legacy-modes\//,
              priority: 30,
            },
            {
              name: "vendor-codemirror-sql",
              test: /node_modules\/@codemirror\/lang-sql\//,
              priority: 30,
            },
            {
              name: "vendor-codemirror-data",
              test: /node_modules\/@codemirror\/lang-(yaml|json|markdown)\//,
              priority: 30,
            },
            {
              name: "vendor-codemirror-lang",
              test: /node_modules\/(@codemirror\/lang-|@lezer\/(?!common|highlight|lr))/,
              priority: 29,
            },
            {
              name: "vendor-codemirror",
              test: /node_modules\/(@codemirror|@lezer|codemirror|crelt|style-mod|w3c-keyname)\//,
              priority: 28,
            },
            {
              name: "vendor-markdown",
              test: /node_modules\/(react-markdown|remark-|rehype-|micromark|mdast|hast|unist|unified|vfile|property-information|comma-separated-tokens|space-separated-tokens)/,
              priority: 25,
            },
            { name: "vendor-icons", test: /node_modules\/lucide-react\//, priority: 25 },
            {
              name: "feature-i18n-zh",
              test: /virtual:conch-i18n\/zh/,
              priority: 24,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-i18n-en",
              test: /virtual:conch-i18n\/en/,
              priority: 24,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-k8s-cloud",
              test: /\/src\/components\/kube\/Kubernetes(Cloud|Aks|Eks|AccessCheck|Log(?!g))/,
              priority: 23,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-k8s-gitops",
              test: /\/src\/components\/kube\/Kubernetes(Argo|Flux|GitOps|Integrations|Metrics|MetricHistory|MultiCluster|Cost|Vulnerability)/,
              priority: 23,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-k8s-ext",
              test: /\/src\/components\/kube\/(Kubernetes(AggregateLogs|IncidentHandoff|ObjectActions|PodDetails|ToolDock|Topology|HealthAudit|ClusterDiff|HelmDetails|HelmInstall|YamlDraft)|Kube(PodFileBrowser|RbacInspector|HelmRepoManager|LogEventTimeline|NodeCapacityBars|PdbImpactPanel|YamlCodeEditor|AiDiagnoseButton)|useKubeIncidentsAndWindows|aggregateLogs\/)/,
              priority: 22,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-k8s-views",
              test: /\/src\/components\/kube\/(Kubernetes(SecurityCenter|DeploymentDetails|Overview|Forwards|RelatedResources|AlertCenter|CelInspector|TeamClusters|QuickJumpModal|Storage|Network|Policy|Autoscaling|Node|Service|Event|Quota|Cron|Secret|Config|Ingress|Gateway|Crd|Catalog|Resource)|Kube(WorkloadsTables|ResourceTableView|DataTable|Dialogs|ClusterCatalog))/,
              priority: 22,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-k8s",
              test: /\/src\/components\/kube\//,
              priority: 20,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-infra",
              test: /\/src\/components\/infra\//,
              priority: 19,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-docker",
              test: /\/src\/(components\/docker\/|lib\/compose)/,
              priority: 20,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-settings",
              test: /\/src\/components\/settings\/(?!(UpdateControl|McpProposalDialog|McpUiBridgeListener)\.tsx)/,
              priority: 18,
              includeDependenciesRecursively: false,
            },
            {
              name: "feature-ops",
              test: /\/src\/(components\/(batch|sftp|scheduler)\/|components\/HostPicker)/,
              priority: 15,
              includeDependenciesRecursively: false,
            },
          ],
        },
      },
    },
  },
});
