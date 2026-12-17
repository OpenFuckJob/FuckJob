import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { MessageInstance } from "antd/es/message/interface";
import { invoke } from "@tauri-apps/api/core";
import { combineInterviewAt, parseInterviewDateTime } from "../../lib/ics";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import type {
  ExtractedInterviewHint,
  InterviewRound,
  JobCrmPatch,
  JobDetail,
  JobListItem,
  JobPipelineStage,
  OfferPackage,
} from "../../types/job-detail";

const AUTO_SAVE_DEBOUNCE_MS = 600;

export function splitInterviewDraft(raw?: string | null): { date: Date | null; note: string } {
  const trimmed = (raw ?? "").trim();
  if (!trimmed) return { date: null, note: "" };
  const parsed = parseInterviewDateTime(trimmed);
  if (parsed) {
    return { date: parsed.date, note: parsed.note };
  }
  return { date: null, note: trimmed };
}

export function createRoundId(): string {
  return `round-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
}

export function nextDefaultRoundName(existingCount: number): string {
  const sequence = ["一面", "二面", "HR 面", "终面"];
  return sequence[Math.min(existingCount, sequence.length - 1)];
}

export function normalizeRounds(rounds?: InterviewRound[] | null): InterviewRound[] {
  if (!rounds || rounds.length === 0) return [];
  return rounds.map((round) => ({
    id: round.id,
    round_name: round.round_name.trim() || "一面",
    scheduled_at: round.scheduled_at?.trim() || null,
    interviewer: round.interviewer?.trim() || null,
    meeting_link: round.meeting_link?.trim() || null,
    outcome: round.outcome?.trim() || "scheduled",
    notes: round.notes?.trim() || null,
  }));
}

export function normalizeOfferPackage(pkg?: OfferPackage | null): OfferPackage | null {
  if (!pkg) return null;
  const base_monthly_k =
    typeof pkg.base_monthly_k === "number" &&
    Number.isFinite(pkg.base_monthly_k) &&
    pkg.base_monthly_k > 0
      ? pkg.base_monthly_k
      : null;
  const months =
    typeof pkg.months === "number" && Number.isFinite(pkg.months) && pkg.months > 0
      ? pkg.months
      : null;
  const bonus_note = pkg.bonus_note?.trim() || null;
  const equity_note = pkg.equity_note?.trim() || null;
  const sign_on_note = pkg.sign_on_note?.trim() || null;
  const commute_note = pkg.commute_note?.trim() || null;
  const deadline = pkg.deadline?.trim() || null;
  if (
    base_monthly_k === null &&
    months === null &&
    bonus_note === null &&
    equity_note === null &&
    sign_on_note === null &&
    commute_note === null &&
    deadline === null
  ) {
    return null;
  }
  return {
    base_monthly_k,
    months,
    bonus_note,
    equity_note,
    sign_on_note,
    commute_note,
    deadline,
  };
}

export function normalizeTags(tags?: string[] | null): string[] {
  if (!tags || tags.length === 0) return [];
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of tags) {
    const trimmed = raw.trim();
    if (!trimmed || seen.has(trimmed)) continue;
    seen.add(trimmed);
    out.push(trimmed);
  }
  return out;
}

function serializeTags(tags?: string[] | null): string {
  return JSON.stringify(normalizeTags(tags));
}

function serializeRounds(rounds?: InterviewRound[] | null): string {
  return JSON.stringify(normalizeRounds(rounds));
}

function serializeOfferPackage(pkg?: OfferPackage | null): string {
  return JSON.stringify(normalizeOfferPackage(pkg));
}

interface SavedCrmSnapshot {
  jobId: string;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
  rounds_json: string;
  offer_json: string;
  tags_json: string;
}

function snapshotFromJob(job: JobDetail): SavedCrmSnapshot {
  return {
    jobId: job.id,
    pipeline_stage: job.pipeline_stage ?? null,
    interview_at: (job.interview_at ?? "").trim(),
    notes: (job.notes ?? "").trim(),
    rounds_json: serializeRounds(job.interview_rounds),
    offer_json: serializeOfferPackage(job.offer_package),
    tags_json: serializeTags(job.tags),
  };
}

function buildCrmPatch(
  baseline: SavedCrmSnapshot,
  nextSnapshot: SavedCrmSnapshot,
  nextRounds: InterviewRound[],
  nextOffer: OfferPackage | null,
  nextTags: string[],
): { patch: JobCrmPatch; hasPatch: boolean } {
  const patch: JobCrmPatch = {};
  let hasPatch = false;
  if (baseline.pipeline_stage !== nextSnapshot.pipeline_stage) {
    patch.pipeline_stage = nextSnapshot.pipeline_stage;
    hasPatch = true;
  }
  if (baseline.interview_at !== nextSnapshot.interview_at) {
    patch.interview_at = nextSnapshot.interview_at || null;
    hasPatch = true;
  }
  if (baseline.notes !== nextSnapshot.notes) {
    patch.notes = nextSnapshot.notes || null;
    hasPatch = true;
  }
  if (baseline.rounds_json !== nextSnapshot.rounds_json) {
    patch.interview_rounds = nextRounds;
    hasPatch = true;
  }
  if (baseline.offer_json !== nextSnapshot.offer_json) {
    patch.offer_package = nextOffer;
    hasPatch = true;
  }
  if (baseline.tags_json !== nextSnapshot.tags_json) {
    patch.tags = nextTags;
    hasPatch = true;
  }
  return { patch, hasPatch };
}

export interface PendingCrmPersist {
  job: JobDetail;
  pipeline_stage: JobPipelineStage | null;
  interview_at: string;
  notes: string;
  interview_rounds: InterviewRound[];
  offer_package: OfferPackage | null;
  tags: string[];
}

export type JobBriefCrmInput = JobDetail &
  Partial<Pick<JobListItem, "effective_stage" | "extracted_interview_hint">>;

export interface UseJobCrmAutoSaveOptions {
  job: JobBriefCrmInput;
  messageApi: MessageInstance;
  onJobUpdated?: (updated: JobDetail) => void;
}

export function useJobCrmAutoSave({
  job,
  messageApi,
  onJobUpdated,
}: UseJobCrmAutoSaveOptions) {
  const initialSplit = useMemo(() => splitInterviewDraft(job.interview_at), [job.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const [stageDraft, setStageDraft] = useState<JobPipelineStage | undefined>(
    job.pipeline_stage ?? undefined,
  );
  const [interviewDateDraft, setInterviewDateDraft] = useState<Date | null>(initialSplit.date);
  const [interviewNoteDraft, setInterviewNoteDraft] = useState<string>(initialSplit.note);
  const [notesDraft, setNotesDraft] = useState(job.notes ?? "");
  const [roundsDraft, setRoundsDraft] = useState<InterviewRound[]>(
    () => job.interview_rounds ?? [],
  );
  const [roundsExpanded, setRoundsExpanded] = useState(false);
  const [offerDraft, setOfferDraft] = useState<OfferPackage>(() => job.offer_package ?? {});
  const [tagsDraft, setTagsDraft] = useState<string[]>(() => normalizeTags(job.tags));
  const [tagsExpanded, setTagsExpanded] = useState(false);
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved">("idle");

  const messageApiRef = useRef(messageApi);
  const savedSnapshotRef = useRef<SavedCrmSnapshot>(snapshotFromJob(job));
  const persistedSnapshotByJobRef = useRef<Map<string, SavedCrmSnapshot>>(
    new Map([[job.id, savedSnapshotRef.current]]),
  );
  const writeQueueByJobRef = useRef<Map<string, Promise<void>>>(new Map());
  const writeSeqByJobRef = useRef<Map<string, number>>(new Map());
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prevJobIdRef = useRef(job.id);
  const loadedJobRef = useRef(job);
  const pendingPersistRef = useRef<PendingCrmPersist | null>(null);
  const mountedRef = useRef(true);
  const onJobUpdatedRef = useRef(onJobUpdated);

  const interviewAtCombined = useMemo(
    () => combineInterviewAt(interviewDateDraft, interviewNoteDraft),
    [interviewDateDraft, interviewNoteDraft],
  );

  const normalizedRounds = useMemo(() => normalizeRounds(roundsDraft), [roundsDraft]);
  const normalizedOffer = useMemo(() => normalizeOfferPackage(offerDraft), [offerDraft]);
  const normalizedTags = useMemo(() => normalizeTags(tagsDraft), [tagsDraft]);
  const roundsJson = useMemo(() => JSON.stringify(normalizedRounds), [normalizedRounds]);
  const offerJson = useMemo(() => JSON.stringify(normalizedOffer), [normalizedOffer]);
  const tagsJson = useMemo(() => JSON.stringify(normalizedTags), [normalizedTags]);

  const resolvedInterview = useMemo(() => {
    if (interviewDateDraft && !Number.isNaN(interviewDateDraft.getTime())) {
      return { date: interviewDateDraft, note: interviewNoteDraft.trim() };
    }
    return parseInterviewDateTime(interviewNoteDraft);
  }, [interviewDateDraft, interviewNoteDraft]);

  const draftRef = useRef({
    stageDraft,
    interviewAtCombined,
    notesDraft,
    normalizedRounds,
    normalizedOffer,
    normalizedTags,
    roundsJson,
    offerJson,
    tagsJson,
  });

  // Keep refs synced in useLayoutEffect (never mutate refs during render) and only while
  // rendering the same job; on the render where `job.id` switches, preserve the previous job
  // & its unsaved draft so the switch effect can flush them before loading the new job.
  useLayoutEffect(() => {
    messageApiRef.current = messageApi;
    onJobUpdatedRef.current = onJobUpdated;
    if (prevJobIdRef.current !== job.id) return;
    loadedJobRef.current = job;
    draftRef.current = {
      stageDraft,
      interviewAtCombined,
      notesDraft,
      normalizedRounds,
      normalizedOffer,
      normalizedTags,
      roundsJson,
      offerJson,
      tagsJson,
    };
    const snap = savedSnapshotRef.current;
    const nextStage = stageDraft ?? null;
    const nextInterviewAt = interviewAtCombined.trim();
    const nextNotes = notesDraft.trim();
    if (
      snap.jobId === job.id &&
      (snap.pipeline_stage !== nextStage ||
        snap.interview_at !== nextInterviewAt ||
        snap.notes !== nextNotes ||
        snap.rounds_json !== roundsJson ||
        snap.offer_json !== offerJson ||
        snap.tags_json !== tagsJson)
    ) {
      pendingPersistRef.current = {
        job,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: nextNotes,
        interview_rounds: normalizedRounds,
        offer_package: normalizedOffer,
        tags: normalizedTags,
      };
    } else {
      pendingPersistRef.current = null;
    }
  });

  const isDirtyAgainstSnapshot = useCallback((snapshot: SavedCrmSnapshot) => {
    const current = draftRef.current;
    return (
      (current.stageDraft ?? null) !== snapshot.pipeline_stage ||
      current.interviewAtCombined.trim() !== snapshot.interview_at ||
      current.notesDraft.trim() !== snapshot.notes ||
      current.roundsJson !== snapshot.rounds_json ||
      current.offerJson !== snapshot.offer_json ||
      current.tagsJson !== snapshot.tags_json
    );
  }, []);

  const persistCrm = useCallback(
    async (silent = false, explicitPending?: PendingCrmPersist) => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }

      const targetJob = explicitPending ? explicitPending.job : loadedJobRef.current;
      const nextStage = explicitPending
        ? explicitPending.pipeline_stage
        : (draftRef.current.stageDraft ?? null);
      const nextInterviewAt = explicitPending
        ? explicitPending.interview_at
        : draftRef.current.interviewAtCombined.trim();
      const nextNotes = explicitPending
        ? explicitPending.notes
        : draftRef.current.notesDraft.trim();
      const nextRounds = explicitPending
        ? normalizeRounds(explicitPending.interview_rounds)
        : draftRef.current.normalizedRounds;
      const nextOffer = explicitPending
        ? normalizeOfferPackage(explicitPending.offer_package)
        : draftRef.current.normalizedOffer;
      const nextTags = explicitPending
        ? normalizeTags(explicitPending.tags)
        : draftRef.current.normalizedTags;
      const nextSnapshot: SavedCrmSnapshot = {
        jobId: targetJob.id,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: nextNotes,
        rounds_json: JSON.stringify(nextRounds),
        offer_json: JSON.stringify(nextOffer),
        tags_json: JSON.stringify(nextTags),
      };

      const isCurrentJob = prevJobIdRef.current === targetJob.id;
      const initialBaseline: SavedCrmSnapshot = isCurrentJob
        ? savedSnapshotRef.current
        : (persistedSnapshotByJobRef.current.get(targetJob.id) ?? snapshotFromJob(targetJob));

      const initialDiff = buildCrmPatch(
        initialBaseline,
        nextSnapshot,
        nextRounds,
        nextOffer,
        nextTags,
      );
      if (!initialDiff.hasPatch) {
        if (isCurrentJob) {
          pendingPersistRef.current = null;
        }
        return;
      }

      if (isCurrentJob) {
        // Advance snapshot immediately so unmount, job switch, or concurrent saves never double-fire
        savedSnapshotRef.current = nextSnapshot;
        pendingPersistRef.current = null;
        if (mountedRef.current) {
          setSaveState("saving");
        }
      }

      const seq = (writeSeqByJobRef.current.get(targetJob.id) ?? 0) + 1;
      writeSeqByJobRef.current.set(targetJob.id, seq);

      const runWrite = async (): Promise<void> => {
        const persistedBaseline =
          persistedSnapshotByJobRef.current.get(targetJob.id) ?? snapshotFromJob(targetJob);
        const { patch, hasPatch } = buildCrmPatch(
          persistedBaseline,
          nextSnapshot,
          nextRounds,
          nextOffer,
          nextTags,
        );
        if (!hasPatch) {
          if (
            mountedRef.current &&
            prevJobIdRef.current === targetJob.id &&
            writeSeqByJobRef.current.get(targetJob.id) === seq
          ) {
            setSaveState("saved");
          }
          return;
        }

        try {
          const result = await invoke<CommandResult<JobDetail>>("job_update_crm", {
            id: targetJob.id,
            patch,
          });
          const isLatest = writeSeqByJobRef.current.get(targetJob.id) === seq;
          if (!result.success) {
            if (mountedRef.current && prevJobIdRef.current === targetJob.id && isLatest) {
              savedSnapshotRef.current = persistedBaseline;
              setSaveState("idle");
            }
            if (!silent && isLatest) {
              messageApiRef.current.error(commandErrorMessage(result.error, "保存面试进度失败"));
            }
            return;
          }

          persistedSnapshotByJobRef.current.set(targetJob.id, nextSnapshot);
          if (!isLatest) {
            // 已有更新的写请求排队在后，忽略过期回包，避免旧 JobDetail 回写覆盖新草稿
            return;
          }
          if (mountedRef.current && prevJobIdRef.current === targetJob.id) {
            setSaveState("saved");
          }
          const authoritativeUpdated: JobDetail = result.data ?? {
            ...targetJob,
            pipeline_stage: nextStage,
            interview_at: nextInterviewAt || null,
            notes: nextNotes || null,
            interview_rounds: nextRounds,
            offer_package: nextOffer,
            tags: nextTags,
          };
          onJobUpdatedRef.current?.(authoritativeUpdated);
        } catch (error) {
          const isLatest = writeSeqByJobRef.current.get(targetJob.id) === seq;
          if (mountedRef.current && prevJobIdRef.current === targetJob.id && isLatest) {
            savedSnapshotRef.current = persistedBaseline;
            setSaveState("idle");
          }
          if (!silent && isLatest) {
            messageApiRef.current.error(String(error));
          }
        }
      };

      const existingQueue = writeQueueByJobRef.current.get(targetJob.id);
      const writePromise = existingQueue ? existingQueue.then(runWrite, runWrite) : runWrite();
      const tail = writePromise.then(
        () => undefined,
        () => undefined,
      );
      writeQueueByJobRef.current.set(targetJob.id, tail);
      void tail.finally(() => {
        if (writeQueueByJobRef.current.get(targetJob.id) === tail) {
          writeQueueByJobRef.current.delete(targetJob.id);
        }
      });
      await writePromise;
    },
    [],
  );

  // Sync drafts when switching to a different job (flushing any pending unsaved edits for the previous job first)
  useEffect(() => {
    if (prevJobIdRef.current !== job.id) {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      const pendingToFlush = pendingPersistRef.current;
      pendingPersistRef.current = null;

      prevJobIdRef.current = job.id;
      loadedJobRef.current = job;
      const split = splitInterviewDraft(job.interview_at);
      setStageDraft(job.pipeline_stage ?? undefined);
      setInterviewDateDraft(split.date);
      setInterviewNoteDraft(split.note);
      setNotesDraft(job.notes ?? "");
      setRoundsDraft(job.interview_rounds ?? []);
      setRoundsExpanded(false);
      setOfferDraft(job.offer_package ?? {});
      setTagsDraft(normalizeTags(job.tags));
      setTagsExpanded(false);
      setSaveState("idle");
      const nextSnap = snapshotFromJob(job);
      savedSnapshotRef.current = nextSnap;
      if (!writeQueueByJobRef.current.has(job.id)) {
        persistedSnapshotByJobRef.current.set(job.id, nextSnap);
      }

      if (pendingToFlush) {
        void persistCrm(true, pendingToFlush);
      }
      return;
    }

    // Same job: reflect external changes (e.g., from Drawer header selector or background refresh)
    if (writeQueueByJobRef.current.has(job.id)) {
      return;
    }
    const stageDirty = (draftRef.current.stageDraft ?? null) !== savedSnapshotRef.current.pipeline_stage;
    if (!stageDirty && (job.pipeline_stage ?? null) !== savedSnapshotRef.current.pipeline_stage) {
      setStageDraft(job.pipeline_stage ?? undefined);
      savedSnapshotRef.current = {
        ...savedSnapshotRef.current,
        pipeline_stage: job.pipeline_stage ?? null,
      };
      persistedSnapshotByJobRef.current.set(job.id, savedSnapshotRef.current);
    }
    if (!isDirtyAgainstSnapshot(savedSnapshotRef.current)) {
      const incomingInterview = (job.interview_at ?? "").trim();
      const incomingNotes = (job.notes ?? "").trim();
      const incomingRoundsJson = serializeRounds(job.interview_rounds);
      const incomingOfferJson = serializeOfferPackage(job.offer_package);
      const incomingTagsJson = serializeTags(job.tags);
      let updatedExternal = false;
      if (incomingInterview !== savedSnapshotRef.current.interview_at) {
        const split = splitInterviewDraft(job.interview_at);
        setInterviewDateDraft(split.date);
        setInterviewNoteDraft(split.note);
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          interview_at: incomingInterview,
        };
        updatedExternal = true;
      }
      if (incomingNotes !== savedSnapshotRef.current.notes) {
        setNotesDraft(job.notes ?? "");
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          notes: incomingNotes,
        };
        updatedExternal = true;
      }
      if (incomingRoundsJson !== savedSnapshotRef.current.rounds_json) {
        setRoundsDraft(job.interview_rounds ?? []);
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          rounds_json: incomingRoundsJson,
        };
        updatedExternal = true;
      }
      if (incomingOfferJson !== savedSnapshotRef.current.offer_json) {
        setOfferDraft(job.offer_package ?? {});
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          offer_json: incomingOfferJson,
        };
        updatedExternal = true;
      }
      if (incomingTagsJson !== savedSnapshotRef.current.tags_json) {
        setTagsDraft(normalizeTags(job.tags));
        savedSnapshotRef.current = {
          ...savedSnapshotRef.current,
          tags_json: incomingTagsJson,
        };
        updatedExternal = true;
      }
      if (updatedExternal) {
        persistedSnapshotByJobRef.current.set(job.id, savedSnapshotRef.current);
      }
    }
  }, [
    isDirtyAgainstSnapshot,
    job,
    job.id,
    job.interview_at,
    job.interview_rounds,
    job.notes,
    job.offer_package,
    job.pipeline_stage,
    job.tags,
    persistCrm,
  ]);

  const crmDirty =
    prevJobIdRef.current === job.id &&
    ((stageDraft ?? null) !== savedSnapshotRef.current.pipeline_stage ||
      interviewAtCombined.trim() !== savedSnapshotRef.current.interview_at ||
      notesDraft.trim() !== savedSnapshotRef.current.notes ||
      roundsJson !== savedSnapshotRef.current.rounds_json ||
      offerJson !== savedSnapshotRef.current.offer_json ||
      tagsJson !== savedSnapshotRef.current.tags_json);

  // 600ms debounced auto-save for CRM fields
  useEffect(() => {
    if (!crmDirty) return;
    setSaveState("idle");
    debounceTimerRef.current = setTimeout(() => {
      debounceTimerRef.current = null;
      void persistCrm(true);
    }, AUTO_SAVE_DEBOUNCE_MS);
    return () => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
    };
  }, [crmDirty, interviewAtCombined, notesDraft, offerJson, persistCrm, roundsJson, stageDraft, tagsJson]);

  // Flush pending edits on unmount (e.g., pressing Esc before 600ms debounce finishes)
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      const pendingToFlush = pendingPersistRef.current;
      pendingPersistRef.current = null;
      if (pendingToFlush) {
        void persistCrm(true, pendingToFlush);
      }
    };
  }, [persistCrm]);

  const applyInterviewHint = useCallback(
    (extractedHint: ExtractedInterviewHint) => {
      const suggested = extractedHint.suggested_time.trim();
      let nextInterviewAt = interviewAtCombined.trim();
      if (suggested && !nextInterviewAt) {
        const split = splitInterviewDraft(suggested);
        nextInterviewAt = combineInterviewAt(split.date, split.note).trim() || suggested;
        setInterviewDateDraft(split.date);
        setInterviewNoteDraft(split.note);
      }

      let nextRounds = roundsDraft;
      const meetingLink = extractedHint.meeting_link?.trim() || "";
      if (meetingLink) {
        const alreadyHasLink = roundsDraft.some(
          (round) => (round.meeting_link ?? "").trim() === meetingLink,
        );
        if (!alreadyHasLink) {
          const firstRoundIdx = roundsDraft.findIndex(
            (round) => round.round_name.trim() === "一面" && !(round.meeting_link ?? "").trim(),
          );
          if (firstRoundIdx >= 0) {
            nextRounds = roundsDraft.map((round, index) =>
              index === firstRoundIdx
                ? {
                    ...round,
                    scheduled_at: round.scheduled_at?.trim() || (nextInterviewAt || null),
                    meeting_link: meetingLink,
                  }
                : round,
            );
          } else {
            nextRounds = [
              ...roundsDraft,
              {
                id: createRoundId(),
                round_name: "一面",
                scheduled_at: nextInterviewAt || null,
                interviewer: null,
                meeting_link: meetingLink,
                outcome: "scheduled",
                notes: null,
              },
            ];
          }
        }
        setRoundsDraft(nextRounds);
        setRoundsExpanded(true);
      }

      const earlyStages = new Set<JobPipelineStage>(["pending", "applied", "replied"]);
      const currentEffective = stageDraft ?? job.effective_stage ?? job.pipeline_stage ?? null;
      const nextStage: JobPipelineStage | null =
        currentEffective === null || earlyStages.has(currentEffective)
          ? "interview_scheduled"
          : (stageDraft ?? null);
      if (nextStage !== (stageDraft ?? null)) {
        setStageDraft(nextStage ?? undefined);
      }

      const normalizedNextRounds = normalizeRounds(nextRounds);
      draftRef.current = {
        ...draftRef.current,
        stageDraft: nextStage ?? undefined,
        interviewAtCombined: nextInterviewAt,
        normalizedRounds: normalizedNextRounds,
        roundsJson: JSON.stringify(normalizedNextRounds),
      };

      void persistCrm(false, {
        job,
        pipeline_stage: nextStage,
        interview_at: nextInterviewAt,
        notes: notesDraft.trim(),
        interview_rounds: normalizedNextRounds,
        offer_package: normalizedOffer,
        tags: normalizedTags,
      });
    },
    [
      interviewAtCombined,
      job,
      normalizedOffer,
      normalizedTags,
      notesDraft,
      persistCrm,
      roundsDraft,
      stageDraft,
    ],
  );

  const handleTagsChange = useCallback(
    (values: string[]) => {
      const nextTags = normalizeTags(values);
      const nextTagsJson = JSON.stringify(nextTags);
      setTagsDraft(nextTags);
      draftRef.current = {
        ...draftRef.current,
        normalizedTags: nextTags,
        tagsJson: nextTagsJson,
      };
      void persistCrm(false, {
        job: loadedJobRef.current,
        pipeline_stage: draftRef.current.stageDraft ?? null,
        interview_at: draftRef.current.interviewAtCombined.trim(),
        notes: draftRef.current.notesDraft.trim(),
        interview_rounds: draftRef.current.normalizedRounds,
        offer_package: draftRef.current.normalizedOffer,
        tags: nextTags,
      });
    },
    [persistCrm],
  );

  const handleAppendNoteTemplate = useCallback((templateBody: string) => {
    setNotesDraft((prev) => {
      const trimmedEnd = prev.trimEnd();
      return trimmedEnd ? `${trimmedEnd}\n\n${templateBody}` : templateBody;
    });
  }, []);

  const handleAddRound = useCallback(() => {
    const newRound: InterviewRound = {
      id: createRoundId(),
      round_name: nextDefaultRoundName(roundsDraft.length),
      scheduled_at: roundsDraft.length === 0 ? interviewAtCombined.trim() || null : null,
      interviewer: null,
      meeting_link: null,
      outcome: "scheduled",
      notes: null,
    };
    setRoundsExpanded(true);
    setRoundsDraft((prev) => [...prev, newRound]);
  }, [interviewAtCombined, roundsDraft.length]);

  const handleUpdateRound = useCallback(
    (roundId: string, patch: Partial<InterviewRound>) => {
      setRoundsDraft((prev) =>
        prev.map((round) => (round.id === roundId ? { ...round, ...patch } : round)),
      );
    },
    [],
  );

  const handleDeleteRound = useCallback((roundId: string) => {
    setRoundsDraft((prev) => prev.filter((round) => round.id !== roundId));
  }, []);

  const handleUpdateOffer = useCallback((patch: Partial<OfferPackage>) => {
    setOfferDraft((prev) => ({ ...prev, ...patch }));
  }, []);

  return {
    stageDraft,
    setStageDraft,
    interviewDateDraft,
    setInterviewDateDraft,
    interviewNoteDraft,
    setInterviewNoteDraft,
    notesDraft,
    setNotesDraft,
    roundsDraft,
    roundsExpanded,
    setRoundsExpanded,
    offerDraft,
    tagsDraft,
    tagsExpanded,
    setTagsExpanded,
    saveState,
    crmDirty,
    interviewAtCombined,
    normalizedRounds,
    normalizedOffer,
    resolvedInterview,
    persistCrm,
    applyInterviewHint,
    handleTagsChange,
    handleAppendNoteTemplate,
    handleAddRound,
    handleUpdateRound,
    handleDeleteRound,
    handleUpdateOffer,
  };
}
