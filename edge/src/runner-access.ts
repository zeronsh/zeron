import type { Verified } from "./auth";
import { AUTH_USER_HEADER, type Env } from "./env";
import {
  CloudflareInternalDurableObjectError,
  isCloudflareInternalDurableObjectError,
  isOverloadedDurableObjectError,
  OverloadedDurableObjectError
} from "./errors";
import { json } from "./http";
import { callOrgRoom } from "./org-room";

const OWN_TTL_MS = 5 * 60_000;
const MAX_CACHE = 10_000;
const own = new Map<string, number>();

export const gatedChat = (chatId: string): string => chatId.split("--sub--", 1)[0] || chatId;

export type RunnerAdmission = { readonly refused: Response } | { readonly refused?: undefined; readonly epoch?: number };

const ADMITTED: RunnerAdmission = {};

const unavailable = () =>
  json(
    {
      error: "unavailable",
      message: "Couldn't check what this Cloud chat reaches; retry."
    },
    503
  );

const rethrowIfDurableObjectError = (e: unknown): void => {
  if (isOverloadedDurableObjectError(e)) {
    throw new OverloadedDurableObjectError(e);
  }
  if (isCloudflareInternalDurableObjectError(e)) {
    throw new CloudflareInternalDurableObjectError(e, { safeToRetry: false, afterRetry: false });
  }
};

const queryRegistryAdmit = async (
  env: Pick<Env, "REGISTRY_ROOMS">,
  auth: Verified,
  ask: { chat: string } | { target: string }
): Promise<{ ok?: unknown; epoch?: unknown }> => {
  const [param, value] = "chat" in ask ? ["chat", ask.chat] : ["target", ask.target];
  const room = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`reg1/${auth.orgId}/${auth.userId}`));
  const query = `device=${encodeURIComponent(auth.deviceId!)}&${param}=${encodeURIComponent(value)}`;
  const reply = await room.fetch(`https://registry/runner-admit?${query}`, {
    headers: { [AUTH_USER_HEADER]: auth.userId }
  });
  if (!reply.ok) throw new Error(`registry ${reply.status}`);
  return (await reply.json()) as { ok?: unknown; epoch?: unknown };
};

const admit = async (
  env: Pick<Env, "REGISTRY_ROOMS"> & Partial<Pick<Env, "ORG_ROOMS">>,
  auth: Verified,
  ask: { chat: string } | { target: string },
  refusal: () => Response,
  now: number
): Promise<RunnerAdmission> => {
  if (!auth.orgId || !auth.deviceId) return { refused: refusal() };
  const [param, value] = "chat" in ask ? ["chat", ask.chat] : ["target", ask.target];
  const key = `${auth.orgId}/${auth.userId}/${auth.deviceId}/${param}/${value}`;
  const until = own.get(key);
  if (until !== undefined && until > now) return ADMITTED;
  own.delete(key);

  let answer: { ok?: unknown; epoch?: unknown };
  try {
    answer = await queryRegistryAdmit(env, auth, ask);
  } catch (e) {
    rethrowIfDurableObjectError(e);
    console.warn("runner gate: registry unavailable", String(e));
    return { refused: unavailable() };
  }

  if (answer.ok === true) {
    if (typeof answer.epoch === "number") return { epoch: answer.epoch };
    if (own.size >= MAX_CACHE) own.clear();
    own.set(key, now + OWN_TTL_MS);
    return ADMITTED;
  }

  if ("chat" in ask && env.ORG_ROOMS) {
    try {
      const rootChatId = await callOrgRoom(
        env as Pick<Env, "ORG_ROOMS">,
        auth.orgId,
        (room) => room.resolveChildRoot(ask.chat),
        { safeToRetry: true }
      );
      if (rootChatId && rootChatId !== ask.chat) {
        const rootAnswer = await queryRegistryAdmit(env, auth, { chat: rootChatId });
        if (rootAnswer.ok === true) {
          if (typeof rootAnswer.epoch === "number") return { epoch: rootAnswer.epoch };
          if (own.size >= MAX_CACHE) own.clear();
          own.set(key, now + OWN_TTL_MS);
          return ADMITTED;
        }
      }
      const shareAccess = await callOrgRoom(
        env as Pick<Env, "ORG_ROOMS">,
        auth.orgId,
        (room) => room.resolveChatAccess(ask.chat, auth.userId),
        { safeToRetry: true }
      );
      if (
        shareAccess &&
        !shareAccess.frozen &&
        (shareAccess.role === "owner" || shareAccess.role === "driver") &&
        shareAccess.hostDeviceId === auth.deviceId
      ) {
        return ADMITTED;
      }
    } catch (e) {
      rethrowIfDurableObjectError(e);
      console.warn("runner gate: org room unavailable", String(e));
      return { refused: unavailable() };
    }
  }

  return { refused: refusal() };
};

export const runnerChatGate = (
  env: Pick<Env, "REGISTRY_ROOMS"> & Partial<Pick<Env, "ORG_ROOMS">>,
  auth: Verified,
  chatId: string,
  now = Date.now()
): Promise<RunnerAdmission> | RunnerAdmission => {
  if (auth.kind !== "runner") return ADMITTED;
  const refusal = () =>
    json(
      {
        error: "not_host",
        message: "This Cloud chat doesn't reach that chat."
      },
      403
    );
  return admit(env, auth, { chat: gatedChat(chatId) }, refusal, now);
};

export const runnerDeviceGate = (
  env: Pick<Env, "REGISTRY_ROOMS">,
  auth: Verified,
  deviceId: string,
  now = Date.now()
): Promise<RunnerAdmission> | RunnerAdmission => {
  if (auth.kind !== "runner" || deviceId === auth.deviceId) return ADMITTED;
  const refusal = () =>
    json(
      {
        error: "forbidden",
        message: "This Cloud chat doesn't reach that device."
      },
      403
    );
  return admit(env, auth, { target: deviceId }, refusal, now);
};
