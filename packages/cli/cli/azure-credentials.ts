import { spawnSync } from "node:child_process";
import { ConfigError } from "./config";

const fields = ["kvu", "kvc", "kvi", "kvs", "kvt"] as const;
export type AzureCredentials = Record<(typeof fields)[number], string>;
export type AzureCredentialOptions = { [K in keyof AzureCredentials]?: string | undefined };

const envName = (field: keyof AzureCredentials) => `SIGN_${field.toUpperCase()}`;
const vaultScript = String.raw`
$ErrorActionPreference = 'Stop'
try { Import-Module Microsoft.PowerShell.SecretManagement -ErrorAction Stop } catch { exit 2 }
$values = @{}
$index = 0
foreach ($field in @(${fields.map((f) => `'${f}'`).join(", ")})) {
    try {
        $value = Microsoft.PowerShell.SecretManagement\Get-Secret -Name ('SIGN_' + $field.ToUpperInvariant()) -AsPlainText
        if ($value -isnot [string] -or [string]::IsNullOrWhiteSpace($value)) { exit (10 + $index) }
        $values[$field] = $value
    } catch { exit (10 + $index) }
    $index++
}
$bytes = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $values -Compress))
[Console]::OpenStandardError().Write($bytes, 0, $bytes.Length)
`;

function readPowerShellVault(): AzureCredentials {
  const shell = Bun.which("pwsh") ?? (process.platform === "win32" && Bun.which("powershell.exe"));
  if (!shell) throw new ConfigError("Install PowerShell (pwsh) to read Azure signing credentials from the vault.");
  const args = ["-NoLogo", "-NoProfile"];
  if (!process.stdin.isTTY) args.push("-NonInteractive");
  // PowerShell's host needs a terminal for the masked unlock prompt. Its stderr is a private pipe for the result.
  const child = spawnSync(shell, [...args, "-Command", vaultScript], {
    stdio: ["inherit", process.stderr.fd, "pipe"],
    encoding: "utf8",
  });
  if (child.status === 2) throw new ConfigError("Install Microsoft.PowerShell.SecretManagement in PowerShell.");
  const failedField = child.status === null ? undefined : fields[child.status - 10];
  if (failedField) {
    throw new ConfigError(
      `PowerShell could not read ${envName(failedField)}. Check that the vault contains a text secret and run in a terminal to unlock it.`,
    );
  }
  if (child.status === 0) {
    try {
      const data: unknown = JSON.parse(child.stderr);
      if (
        typeof data === "object" &&
        data !== null &&
        fields.every((field) => {
          const value: unknown = Reflect.get(data, field);
          return typeof value === "string" && value.trim();
        })
      ) {
        return data as AzureCredentials;
      }
    } catch {
      // JSON parser errors can include the secret text.
    }
  }
  throw new ConfigError(
    "PowerShell failed to return Azure signing credentials. Check the registered vault in PowerShell.",
  );
}

export function resolveAzureCredentials(input: AzureCredentialOptions = {}, powershellVault = false): AzureCredentials {
  if (powershellVault) {
    if (fields.some((field) => input[field] !== undefined)) {
      throw new ConfigError("Choose either PowerShell vault credentials or direct Azure signing credentials.");
    }
    return readPowerShellVault();
  }
  const result: Partial<AzureCredentials> = {};
  for (const field of fields) {
    const value = input[field] ?? process.env[envName(field)];
    if (!value?.trim()) throw new ConfigError(`Azure signing requires --${field} or ${envName(field)}.`);
    result[field] = value;
  }
  return result as AzureCredentials;
}
