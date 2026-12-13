/**
 * Money as a sokkel server sends it (`sokkel-money`): whole minor units of a currency and its ISO 4217
 * code, `{ minor: 12900, currency: 'NOK' }` for 129.00 kroner. Never a float on the wire.
 *
 * @module
 */

/** An amount: whole minor units of an ISO 4217 currency. */
export interface Money {
    /** Whole minor units, such as cents. */
    minor: number
    /** The currency's ISO 4217 code, such as `EUR`. */
    currency: string
}

/**
 * `minor` units of `currency`.
 *
 * @example
 * ```ts
 * money(12900, 'NOK') // { minor: 12900, currency: 'NOK' }
 * ```
 */
export function money(minor: number, currency: string): Money {
    return { minor, currency }
}

/**
 * The sum of amounts in one currency, or zero in `currency` for none. An amount in another currency
 * is an error rather than a wrong sum.
 *
 * @example
 * ```ts
 * sumMoney([money(100, 'EUR'), money(250, 'EUR')], 'EUR') // { minor: 350, currency: 'EUR' }
 * ```
 */
export function sumMoney(amounts: readonly Money[], currency: string): Money {
    let total = 0
    for (const each of amounts) {
        if (each.currency !== currency) throw new Error(`${each.currency} is not ${currency}`)
        total += each.minor
    }
    return money(total, currency)
}

/**
 * How many decimals the browser writes `currency` with, in `locale`; 2 for a code it does not know.
 * A server's list is the better source where there is one: browsers differ from ISO 4217 for a few
 * currencies (the Iraqi dinar, for one).
 *
 * @example
 * ```ts
 * browserDecimals('JPY', 'en-US') // 0
 * ```
 */
export function browserDecimals(currency: string, locale?: string): number {
    try {
        return new Intl.NumberFormat(locale, { style: 'currency', currency }).resolvedOptions().maximumFractionDigits ?? 2
    } catch {
        return 2
    }
}

/** How {@link formatMoney} writes an amount. */
export interface MoneyFormat {
    /** The BCP 47 locale to write in; the browser's by default. */
    locale?: string
    /** The currency's decimals; the browser's ({@link browserDecimals}) by default. */
    decimals?: number
    /** Writes the decimals even when the amount is whole; by default a whole amount drops them. */
    keepDecimals?: boolean
}

/**
 * An amount as `locale` writes it in its currency, the decimals dropped when the amount is whole. A
 * currency the browser does not know is written as the number and its code.
 *
 * @example
 * ```ts
 * formatMoney(money(12950, 'EUR'), { locale: 'en-US' }) // '€129.50'
 * formatMoney(money(12900, 'EUR'), { locale: 'en-US' }) // '€129'
 * ```
 */
export function formatMoney(amount: Money, format: MoneyFormat = {}): string {
    const decimals = format.decimals ?? browserDecimals(amount.currency, format.locale)
    // A negated zero is -0, which would be written with a minus sign.
    const value = amount.minor / 10 ** decimals || 0
    const fraction = format.keepDecimals === true || !Number.isInteger(value) ? decimals : 0
    try {
        return new Intl.NumberFormat(format.locale, {
            style: 'currency',
            currency: amount.currency,
            minimumFractionDigits: fraction,
            maximumFractionDigits: decimals,
        }).format(value)
    } catch {
        return `${value.toFixed(decimals)} ${amount.currency}`
    }
}

/**
 * An amount in major units, as typed in a field, to whole minor units of a currency with `decimals`.
 *
 * @example
 * ```ts
 * toMinor(12.5, 2) // 1250
 * ```
 */
export function toMinor(major: number, decimals: number): number {
    return Math.round(major * 10 ** decimals)
}

/**
 * Minor units to major units, for a field that takes them.
 *
 * @example
 * ```ts
 * toMajor(1250, 2) // 12.5
 * ```
 */
export function toMajor(minor: number, decimals: number): number {
    return minor / 10 ** decimals
}
