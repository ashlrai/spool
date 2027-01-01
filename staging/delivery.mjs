/** Source only. The preview has no delivery route. A future caller must check the
 * invitation, origin, rate limits and budget before supplying a bound signInWithOtp. */
export async function requestCode(input, signInWithOtp) {
  const { method, destination, captchaToken } = input ?? {}
  const email = method === 'email', sms = method === 'sms'
  const unavailable = { step: 'retry', message: 'We couldn’t confirm delivery. If no code arrives, try again later.' }
  if ((!email && !sms) || typeof signInWithOtp !== 'function') return unavailable
  if (typeof destination !== 'string' || (email
    ? destination.length > 254 || !/^[^\s@\p{C}]+@[^\s@\p{C}]+$/u.test(destination)
    : !/^\+[1-9]\d{1,14}$/.test(destination))) {
    return { step: 'retry', message: email ? 'Check your email address.' : 'Include the country code, starting with +.' }
  }
  const check = { step: 'retry', message: 'Please repeat the security check.' }
  if (typeof captchaToken !== 'string' || !captchaToken.trim()) return check
  const options = { shouldCreateUser: false, captchaToken }
  try {
    const result = await signInWithOtp(email
      ? { email: destination, options }
      : { phone: destination, options: { ...options, channel: 'sms' } })
    const error = result?.error
    if (error !== null && (typeof error?.code !== 'string' || error.name === 'AuthRetryableFetchError')) return unavailable
    if (error?.code === 'captcha_failed') return check
    if (error?.code === 'over_request_rate_limit') {
      return { step: 'wait', message: 'Too many requests. Wait a few minutes before trying again.' }
    }
    // Even a recipient-specific limit or a failed send can reveal a registered address.
    // Never echo the provider reply, promise delivery, or treat this step as verification.
    return { step: 'code', message: email
      ? 'If this email is linked, check your inbox and spam folder for a code.'
      : 'If this number is linked, look for a text message with your code.' }
  } catch {
    return unavailable
  }
}
