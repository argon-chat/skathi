import { cases, cost, DECLARATIONS, IMPORTS, parts } from "../../cli/test/sk-noise-table";
import { shaderTable } from "./_shader-table";

await shaderTable({
  label: "shader-noise-2",
  imports: IMPORTS,
  macCasesPerEffect: 3,
  declarations: DECLARATIONS,
  cases: parts(cases(), cost)[1]!,
});
