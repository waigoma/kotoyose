// Limits: pure helpers that convert between the MiB shown in the form and the bytes the server stores.

export const MIB = 1024 * 1024;

/** `2` for 2 MiB, `0.5` for 512 KiB; at most 4 decimals, no trailing zeros. */
export function mibText(bytes) {
  const value = Number(bytes) / MIB;
  return Number.isFinite(value) ? String(Number(value.toFixed(4))) : "";
}

/** `2 MiB`, `0.5 MiB`. */
export function mibLabel(bytes) {
  return `${mibText(bytes)} MiB`;
}

/** Whole bytes for a MiB value typed as text (decimals allowed), or null when it is not a positive number. */
export function mibToBytes(text) {
  const raw = String(text ?? "").trim();
  if (!/^\d+(\.\d+)?$/.test(raw)) return null;
  const bytes = Math.round(Number(raw) * MIB);
  return Number.isSafeInteger(bytes) && bytes > 0 ? bytes : null;
}

/**
 * Validate the two form values against the bounds the server reports (the server still has the last word).
 * @returns {{ file_bytes: number, skill_bytes: number } | { error: string }}
 */
export function parseLimits(fileText, skillText, bounds) {
  const file = mibToBytes(fileText);
  const skill = mibToBytes(skillText);
  const { file_bytes: fileBounds, skill_bytes: skillBounds } = bounds;
  if (file === null) return { error: "Skill file size must be a number of MiB, e.g. 2 or 0.5." };
  if (skill === null) return { error: "Skill total size must be a number of MiB, e.g. 16." };
  if (file < fileBounds.min || file > fileBounds.max) {
    return { error: `Skill file size must be between ${mibLabel(fileBounds.min)} and ${mibLabel(fileBounds.max)}.` };
  }
  if (skill < file || skill > skillBounds.max) {
    return { error: `Skill total size must be between the file size (${mibLabel(file)}) and ${mibLabel(skillBounds.max)}.` };
  }
  return { file_bytes: file, skill_bytes: skill };
}
