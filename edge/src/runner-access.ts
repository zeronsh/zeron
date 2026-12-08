import type { Verified } from "./auth";
import { AUTH_USER_HEADER, type Env } from "./env";
import { isOverloadedDurableObjectError } from "./errors";
import { json } from "./http";

const OWN_TTL_MS = 5 * 60_000;
const MAX_CACHE = 10_000;
const own = new Map<string, number>();

export const gatedChat = (chatId: string): string => chatId.split("--sub--", 1)[0] || chatId;

export type RunnerAdmission = { readonly refused: Response } | { readonly refused?: undefined; readonly epoch?: number };

const ADMITTED: RunnerAdmission = {};

const admit = async (
  env: Pick<Env, "REGISTRY_ROOMS">,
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

  const room = env.REGISTRY_ROOMS.get(env.REGISTRY_ROOMS.idFromName(`reg1/${auth.orgId}/${auth.userId}`));
  let answer: { ok?: unknown; epoch?: unknown };
  try {
    const query = `device=${encodeURIComponent(auth.deviceId)}&${param}=${encodeURIComponent(value)}`;
    const reply = await room.fetch(`https://registry/runner-admit?${query}`, {
      headers: { [AUTH_USER_HEADER]: auth.userId }
    });
    if (!reply.ok) throw new Error(`registry ${reply.status}`);
    answer = (await reply.json()) as typeof answer;
  } catch (e) {
    console.warn("runner gate: registry unavailable", String(e));
    if (isOverloadedDurableObjectError(e)) {
      return {
        refused: new Response(
          JSON.stringify({
            error: "overloaded",
            message: "Couldn't check what this Cloud chat reaches; back off and retry."
          }),
          {
            status: 503,
            headers: { "content-type": "application/json", "retry-after": "5" }
          }
        )
      };
    }
    return {
      refused: json(
        {
          error: "unavailable",
          message: "Couldn't check what this Cloud chat reaches; retry."
        },
        503
      )
    };
  }
  if (answer.ok !== true) return { refused: refusal() };
  if (typeof answer.epoch === "number") return { epoch: answer.epoch };
  if (own.size >= MAX_CACHE) own.clear();
  own.set(key, now + OWN_TTL_MS);
  return ADMITTED;
};

export const runnerChatGate = (
  env: Pick<Env, "REGISTRY_ROOMS">,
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
