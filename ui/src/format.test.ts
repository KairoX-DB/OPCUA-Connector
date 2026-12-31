import { expect, test } from 'vitest'
import { ago, alarmState, bytes, parseTags, show, speed, tagText } from './format.ts'

test('speeds read like people say them', () => {
  expect([100, 250, 1000, 90_000, 60_000, 3_600_000].map(speed)).toEqual(['0.1 s', '0.25 s', '1 s', '90 s', '1 min', '1 h'])
})
test('sizes and ages', () => {
  expect([0, 999, 1500, 2_000_000, 12_345_678_901].map(bytes)).toEqual(['0 B', '999 B', '1.5 KB', '2 MB', '12 GB'])
  expect([400, 59_000, 61_000, 7_200_000, 90_000_000].map(ago)).toEqual(['0 s', '59 s', '1 min', '2 h', '1 d'])
})
test('values', () => {
  expect([1, 0.1 + 0.2, true, 'a', null].map(show)).toEqual(['1', '0.3', 'true', 'a', ''])
})
test('the state of an alarm', () => {
  expect(alarmState({ active: true, acknowledged: false, shelved: false })).toBe('Active, not acknowledged')
  expect(alarmState({ enabled: false, active: null })).toBe('Disabled')
})
test('tags are written as name=value', () => {
  expect(parseTags(' site=kolkata, area = boiler ,')).toEqual({ tags: { site: 'kolkata', area: 'boiler' } })
  expect(parseTags('eq=a=b').tags).toEqual({ eq: 'a=b' })
  for (const bad of ['site', '=x', 'site=']) expect(parseTags(bad).problem).toContain('name=value')
  expect(tagText({ a: '1', b: '2' })).toBe('a=1, b=2')
})
