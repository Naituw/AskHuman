// `useSessionMarks()` for a component that draws marks: it follows the store for as long as the component lives.
import { getCurrentScope, onScopeDispose } from "vue";
import { markOf, sessionMarks, watchSessionMarks } from "./sessionMarkStore";

export function useSessionMarks() {
  if (getCurrentScope()) onScopeDispose(watchSessionMarks());
  return { marks: sessionMarks, markOf };
}
