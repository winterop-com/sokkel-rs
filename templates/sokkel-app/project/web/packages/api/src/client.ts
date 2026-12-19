/**
 * What this app calls itself in `X-Client` on every request and in the live feed's address. The
 * server keeps each app's session in a cookie of its own, picked by this name, and the cookie counts
 * only on a request that sends it: a page on another site cannot.
 */
export const CLIENT = 'app'
