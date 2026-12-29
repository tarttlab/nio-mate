import { localFetch } from "./local-api";
export type StorageFileKind = "config" | "data";

export interface StorageFileEntry {
  id: string;
  label: string;
  path: string;
  kind: StorageFileKind;
  exists: boolean;
  sizeBytes: number | null;
  modifiedAt: number | null;
}

export interface StorageFilesResponse {
  ok: boolean;
  dataDir: string;
  userDataDir: string;
  envFile: string;
  files: StorageFileEntry[];
  error?: string;
}

export function formatFileSize(bytes: number | null): string {
  if (bytes == null) return "—";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export async function fetchStorageFiles(): Promise<StorageFilesResponse> {
  const res = await localFetch("/api/storage-files");
  const data = (await res.json()) as StorageFilesResponse;
  if (!res.ok || !data.ok) {
    throw new Error(data.error ?? `无法加载文件列表 (${res.status})`);
  }
  return data;
}

export interface BackupBundle {
  ok?: boolean;
  format: string;
  version: number;
  exportedAt: number;
  files: Record<string, unknown>;
  error?: string;
}

export function saveFile(name: string, file: Blob) {
  const url = URL.createObjectURL(file);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

export async function downloadBackup(automatic = false): Promise<{ count: number; verified: boolean; exportedAt: number }> {
  const res = await localFetch("/api/backup?" + (automatic ? "automatic=1" : "verified=1"));
  const data = (await res.json()) as BackupBundle & { payload?: string; sha256?: string };
  if (!res.ok || !data.ok) throw new Error(data.error ?? `导出失败 (${res.status})`);
  const verified = data.format === "nio-mate-verified-backup";
  if (automatic && !verified) throw new Error("当前服务器不支持已校验自动备份");
  const bundle = verified && typeof data.payload === "string" ? JSON.parse(data.payload) as BackupBundle : data;
  const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
  const blob = new Blob([JSON.stringify(data)], { type: "application/json" });
  saveFile(`nio-mate-${automatic ? "automatic-" : ""}backup-${stamp}.json`, blob);
  return { count: Object.keys(bundle.files ?? {}).length, verified, exportedAt: bundle.exportedAt };
}

export async function restoreBackup(file: File): Promise<string[]> {
  if (file.size > 64_000_000) throw new Error("备份文件超过 64 MB");
  let parsed: unknown;
  try {
    parsed = JSON.parse(await file.text());
  } catch {
    throw new Error("备份文件不是合法 JSON");
  }
  const res = await localFetch("/api/backup", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(parsed),
  });
  const data = (await res.json()) as { ok?: boolean; imported?: string[]; error?: string };
  if (!res.ok || !data.ok) throw new Error(data.error ?? `恢复失败 (${res.status})`);
  return data.imported ?? [];
}
