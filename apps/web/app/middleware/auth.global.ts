/**
 * Route guard: public auth pages live under `/{centerSlug}/...`, the
 * portal under `/dashboard`. Signed-out visitors are sent to the login
 * page of the last used center; signed-in users hitting an auth page
 * go to the portal, and a temporary password forces change-password.
 */
const PUBLIC_SUFFIXES = ['login', 'forgot-password', 'reset-password', 'activate', 'register'];

export default defineNuxtRouteMiddleware(async (to) => {
  const auth = useAuthStore();
  await auth.restore();

  const segments = to.path.split('/').filter(Boolean);
  const isPublicAuth =
    segments.length === 2 && PUBLIC_SUFFIXES.includes(segments[1] as string);
  const isDashboard = segments[0] === 'dashboard';

  if (isDashboard && !auth.isSignedIn) {
    const slug = auth.centerSlug ?? 'trung-tam';
    return navigateTo(`/${slug}/login`);
  }

  if (auth.isSignedIn && auth.user?.mustChangePassword && to.path !== '/dashboard/change-password') {
    return navigateTo('/dashboard/change-password');
  }

  if (isPublicAuth && auth.isSignedIn) {
    return navigateTo(
      auth.user?.mustChangePassword ? '/dashboard/change-password' : '/dashboard',
    );
  }
});
