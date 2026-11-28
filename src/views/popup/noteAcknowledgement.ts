import type { AskRequest, PopupSubmission } from "../../lib/types";

export function noteAcknowledgement(request: AskRequest): PopupSubmission {
  return {
    answers: [{
      selectedOptions: [request.questions[0].predefinedOptions[0].text],
      userInput: "",
      images: [],
      files: [],
    }],
  };
}
