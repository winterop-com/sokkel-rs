import { describe, expect, test } from 'bun:test'

import { browserDecimals, formatMoney, money, sumMoney, toMajor, toMinor } from './money'

describe('formatMoney', () => {
    test('writes the decimals of an amount with a fraction, and drops them for a whole one', () => {
        expect(formatMoney(money(12950, 'EUR'), { locale: 'en-US' })).toBe('€129.50')
        expect(formatMoney(money(12900, 'EUR'), { locale: 'en-US' })).toBe('€129')
        expect(formatMoney(money(12900, 'EUR'), { locale: 'en-US', keepDecimals: true })).toBe('€129.00')
    })

    test("takes the currency's decimals when given", () => {
        expect(formatMoney(money(12345, 'EUR'), { locale: 'en-US', decimals: 3 })).toBe('€12.345')
        expect(formatMoney(money(500, 'JPY'), { locale: 'en-US' })).toBe('¥500')
    })

    test('never writes a negative zero', () => {
        expect(formatMoney(money(-0, 'EUR'), { locale: 'en-US' })).toBe('€0')
    })

    test('writes an unknown code as the number and the code', () => {
        expect(formatMoney(money(1250, 'XX1'), { locale: 'en-US' })).toBe('12.50 XX1')
    })
})

describe('amounts', () => {
    test('sums one currency, and refuses another', () => {
        expect(sumMoney([money(100, 'EUR'), money(250, 'EUR')], 'EUR')).toEqual(money(350, 'EUR'))
        expect(sumMoney([], 'NOK')).toEqual(money(0, 'NOK'))
        expect(() => sumMoney([money(100, 'EUR'), money(1, 'NOK')], 'EUR')).toThrow('NOK is not EUR')
    })

    test('turns typed major units into minor and back', () => {
        expect(toMinor(12.5, 2)).toBe(1250)
        expect(toMinor(0.1 + 0.2, 2)).toBe(30)
        expect(toMajor(1250, 2)).toBe(12.5)
        expect(toMinor(7, 0)).toBe(7)
    })

    test("knows the browser's decimals", () => {
        expect(browserDecimals('JPY', 'en-US')).toBe(0)
        expect(browserDecimals('EUR', 'en-US')).toBe(2)
        expect(browserDecimals('not a code')).toBe(2)
    })
})
