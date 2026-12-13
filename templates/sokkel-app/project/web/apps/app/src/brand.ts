/**
 * The app's look at the door: the picture on the sign-in screen's brand pane. `street-route` draws
 * a route through streets (`StreetRoute`), `flow-lines` a graph of nodes joined by curved lines
 * (`FlowLines`); both ship with sokkel-ui. scripts/new-project.sh sets it with `--art`.
 */
export type SignInArt = 'street-route' | 'flow-lines'

export const SIGN_IN_ART: SignInArt = 'street-route'
