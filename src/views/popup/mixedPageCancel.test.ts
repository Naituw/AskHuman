// @vitest-environment node
import { expect, it } from "vitest";
import { discardedSelections } from "./mixedPageCancel";

it("counts one selected todo ID even when picked from both sources", () => {
  const questions = [{ predefinedOptions: [
    { text: "Review the deployment", recommended: false, todoId: "review" },
    { text: "Finish this turn", recommended: false },
  ] }];
  expect(discardedSelections(questions, ["   "], [["Review the deployment", "Finish this turn"]], ["review"]))
    .toEqual({ answers: 1, selectedTodos: 1 });
});
