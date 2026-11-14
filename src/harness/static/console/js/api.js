// Thin wrapper over the existing admin API. Same-origin requests reuse the browser's Basic credentials.

export class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

function enc(value) {
  return encodeURIComponent(value);
}

function describeDetail(status, data) {
  const detail = data && data.detail;
  if (typeof detail === "string") return detail;
  if (Array.isArray(detail)) {
    return detail
      .map((item) => {
        const field = (item.loc || []).slice(1).join(".");
        return field ? `${field}: ${item.msg}` : item.msg;
      })
      .join("; ");
  }
  return `Request failed (${status})`;
}

async function request(method, path, body) {
  const init = { method, credentials: "same-origin", headers: { Accept: "application/json" } };
  if (body !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  let response;
  try {
    response = await fetch(path, init);
  } catch (cause) {
    throw new ApiError(0, "Could not reach the server.");
  }
  const text = await response.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch (cause) {
      data = null;
    }
  }
  if (!response.ok) throw new ApiError(response.status, describeDetail(response.status, data));
  return data;
}

export const api = {
  config: () => request("GET", "/admin/config"),
  poolState: () => request("GET", "/admin/pools/state"),
  apiKeys: () => request("GET", "/admin/api-keys"),
  interactions: (limit) => request("GET", `/admin/interactions?limit=${Number(limit)}`),
  providerModels(provider, params = {}) {
    const query = new URLSearchParams(
      Object.entries(params).filter(([, value]) => value),
    ).toString();
    const suffix = query ? `?${query}` : "";
    return request("GET", `/admin/providers/${enc(provider)}/models${suffix}`);
  },
  createRoute: (name, body) => request("POST", `/admin/routes/${enc(name)}`, body),
  updateRoute: (name, body) => request("PUT", `/admin/routes/${enc(name)}`, body),
  deleteRoute: (name) => request("DELETE", `/admin/routes/${enc(name)}`),
  renameRoute: (name, newName) => request("POST", `/admin/routes/${enc(name)}/rename`, { new_name: newName }),
  ackRoute: (name) => request("POST", `/admin/routes/${enc(name)}/ack`, {}),
  revokeRouteAck: (name) => request("DELETE", `/admin/routes/${enc(name)}/ack`),
};
