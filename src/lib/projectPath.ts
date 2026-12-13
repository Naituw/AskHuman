/** Use the same drive path for UI labels and comparisons. Keep the original key for IPC. */
export function displayProjectPath(path: string): string {
  return path.replace(/^\\\\\?\\(?=[a-z]:\\)/i, "");
}

/** Compare display paths at a directory boundary, including drive roots. */
export function isInProject(path: string, project: string): boolean {
  const separator = /^(?:[a-z]:\\|\\\\)/i.test(project) ? "\\" : "/";
  return path === project || path.startsWith(project.endsWith(separator) ? project : project + separator);
}
