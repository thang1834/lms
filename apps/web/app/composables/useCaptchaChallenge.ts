import { ApiClientError, type CaptchaChallenge, type CaptchaPurpose } from '@lms/api-client';

/**
 * CAPTCHA step for register/sign-in (feature 102): the
 * first submit goes without a challenge; only when the
 * backend answers CAPTCHA_REQUIRED/CAPTCHA_INVALID does the
 * page fetch a challenge for the attempted identity, show
 * the prompt, and resend with the answer. Policy off or
 * fail-open means the challenge never appears.
 */
export function useCaptchaChallenge(purpose: CaptchaPurpose) {
  const api = useApi();
  const challenge = ref<CaptchaChallenge | null>(null);
  const answer = ref('');

  /** True when the error asks for a (fresh) CAPTCHA. */
  function isCaptchaError(error: unknown): boolean {
    return (
      error instanceof ApiClientError &&
      (error.code === 'CAPTCHA_REQUIRED' || error.code === 'CAPTCHA_INVALID')
    );
  }

  /** Fetches a fresh challenge for the attempted identity. */
  async function refresh(email: string, centerSlug: string | null): Promise<void> {
    answer.value = '';
    challenge.value = await api.post<CaptchaChallenge>('/api/v1/auth/captcha/challenge', {
      purpose,
      email,
      centerSlug: centerSlug ?? undefined,
    });
  }

  /** Fields to merge into the register/login body, if solved. */
  function fields(): { captchaChallengeId?: string; captchaAnswer?: string } {
    if (!challenge.value?.required || !challenge.value.challengeId) return {};
    return {
      captchaChallengeId: challenge.value.challengeId,
      captchaAnswer: answer.value.trim(),
    };
  }

  const visible = computed(() => Boolean(challenge.value?.required));

  return { challenge, answer, visible, isCaptchaError, refresh, fields };
}
