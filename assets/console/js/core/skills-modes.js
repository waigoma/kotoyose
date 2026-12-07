// How a library's skills reach the agent: the choices (as the server's `skills_mode` accepts them) and their labels,
// shared by the alias form and the toolset form.

export const SKILLS_MODES = ["index", "inline"];

export const SKILLS_MODE_LABELS = {
  index: "Index (name, description, path; agent reads on demand)",
  inline: "Inline (inject SKILL.md body)",
};

export const SKILLS_MODE_SHORT_LABELS = {
  index: "A list to load from",
  inline: "Full text up front",
};
