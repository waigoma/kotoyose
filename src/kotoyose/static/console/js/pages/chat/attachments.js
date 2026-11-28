const MAX_IMAGE_BYTES = 20 * 1024 * 1024;
const MAX_TEXT_FILE_BYTES = 256 * 1024;
const MAX_TOTAL_TEXT_BYTES = 512 * 1024;
const IMAGE_MIMES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
export function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

function readAsDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
    reader.readAsDataURL(file);
  });
}

function readAsText(file) {
  if (typeof file.text === "function") return file.text();
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new Error(`Could not read ${file.name}`));
    reader.readAsText(file);
  });
}

function looksBinary(text) {
  return text.includes("\u0000");
}

export function composeOutgoingContent(rawText, attachments) {
  const textAttachments = attachments.filter((item) => item.kind === "text");
  const imageAttachments = attachments.filter((item) => item.kind === "image");
  const prefix = textAttachments
    .map((item) => `<attached_file name="${item.name.replaceAll('"', "'")}">\n${item.text}\n</attached_file>`)
    .join("\n\n");
  const fullText = prefix ? (rawText ? `${prefix}\n\n${rawText}` : prefix) : rawText;
  if (!imageAttachments.length) return fullText;
  const parts = [];
  if (fullText) parts.push({ type: "text", text: fullText });
  for (const img of imageAttachments) {
    parts.push({ type: "image_url", image_url: { url: img.dataUrl } });
  }
  return parts;
}

export async function readAttachments(fileList, getAttachments, onError) {
  let totalTextBytes = getAttachments()
    .filter((item) => item.kind === "text")
    .reduce((sum, item) => sum + item.size, 0);
  for (const file of Array.from(fileList || [])) {
    if (IMAGE_MIMES.has(file.type)) {
      if (file.size > MAX_IMAGE_BYTES) {
        onError(`${file.name} exceeds the 20 MiB image limit.`);
        continue;
      }
      const dataUrl = await readAsDataUrl(file);
      getAttachments().push({ kind: "image", name: file.name, size: file.size, mime: file.type, dataUrl });
    } else {
      if (file.size > MAX_TEXT_FILE_BYTES) {
        onError(`${file.name} exceeds the 256 KiB text attachment limit.`);
        continue;
      }
      if (totalTextBytes + file.size > MAX_TOTAL_TEXT_BYTES) {
        onError("Total text attachments exceed 512 KiB.");
        continue;
      }
      const text = await readAsText(file);
      if (looksBinary(text)) {
        onError(`${file.name} appears to be binary (only PNG/JPEG/GIF/WebP images and text files are supported).`);
        continue;
      }
      totalTextBytes += file.size;
      getAttachments().push({ kind: "text", name: file.name, size: file.size, text });
    }
  }
}
