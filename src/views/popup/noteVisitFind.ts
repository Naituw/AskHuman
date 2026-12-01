import { effectScope, shallowRef, type Ref, type ShallowRef } from "vue";
import { useFindSession, type FindParticipant, type FindSession } from "./useFindSession";

export interface NoteFindMember {
  session: ShallowRef<FindSession>;
  previewOwned: Readonly<Ref<boolean>>;
  join(participant: FindParticipant): () => void;
}

export type NoteVisitFind = ReturnType<typeof createNoteVisitFind>;

export function createNoteVisitFind(
  participants: Readonly<Ref<readonly FindParticipant[]>>,
  active: Readonly<Ref<boolean>>,
) {
  const contentRef = shallowRef<HTMLElement | null>(null);
  const lifetime = effectScope(true);
  const session = lifetime.run(() => useFindSession({ participants, active, contentRef }))!;
  return { contentRef, session, dispose: () => lifetime.stop() };
}
