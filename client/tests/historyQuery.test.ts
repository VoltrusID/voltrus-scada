// SCADA-16 B4/B5: the web asked for every tag of a screen when one tag's detail was open,
// and dropped the min/max arrays of agg=minmax.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { bandPoints, chartPoints, csvExportUrl, historyUrl } from '../src/historyQuery.ts'
import { expandCompactData } from '../src/utils.ts'

test('history URL names the screen, or the one tag of a detail view', () => {
  assert.equal(historyUrl({ range: '30m', screen: 'all' }), '/api/v1/history?range=30m')
  assert.equal(historyUrl({ range: '1h', screen: 'plant' }), '/api/v1/history?range=1h&screen=plant')
  assert.equal(
    historyUrl({ range: '6h', sensor: 'inv.p', detail: 'auto', agg: 'minmax' }),
    '/api/v1/history?range=6h&sensor=inv.p&agg=minmax',
  )
})

test('full detail sends no aggregation', () => {
  assert.equal(
    historyUrl({ range: '24h', sensor: 'a', detail: 'full', agg: 'minmax' }),
    '/api/v1/history?range=24h&sensor=a&detail=full',
  )
})

test('tag keys are escaped in the URL', () => {
  assert.equal(
    historyUrl({ range: '30m', sensor: 'a&b c' }),
    '/api/v1/history?range=30m&sensor=a%26b+c',
  )
})

test('min and max arrays become the lo/hi of each point', () => {
  const out = expandCompactData({
    p: { values: [2, 4], min: [1, 3], max: [3, 5], start: 1000, interval: 500, count: 2 },
    q: { values: [7], start: 0, interval: 1000, count: 1 },
  })
  assert.deepEqual(out.p, [
    { ts: 1000, value: 2, lo: 1, hi: 3 },
    { ts: 1500, value: 4, lo: 3, hi: 5 },
  ])
  assert.deepEqual(out.q, [{ ts: 0, value: 7 }], 'no band without min/max')
})

test('a band of the wrong length is ignored', () => {
  const out = expandCompactData({ p: { values: [2, 4], min: [1], max: [3], start: 0, interval: 1 } })
  assert.deepEqual(out.p, [{ ts: 0, value: 2 }, { ts: 1, value: 4 }])
})

test('band points are epoch seconds, ordered, and need both edges', () => {
  const band = bandPoints([
    { ts: 3000, value: 2, lo: 1, hi: 3 },
    { ts: 1000, value: 2, lo: 0, hi: 4 },
    { ts: 2000, value: 2, lo: 1 },
    { ts: 4000, value: 2 },
    { ts: 5000, value: 2, lo: NaN, hi: 3 },
  ])
  assert.deepEqual(band, [
    { time: 1, lo: 0, hi: 4 },
    { time: 3, lo: 1, hi: 3 },
  ])
})

// SCADA-17 B10: tag keys are not unique, so the web reads /history keyed by data source id.
test('history can be keyed by data source id', () => {
  assert.equal(
    historyUrl({ range: '30m', keyedBy: 'id' }),
    '/api/v1/history?range=30m&keyed_by=id',
  )
  assert.equal(
    historyUrl({ range: '1h', screen: 'plant', sensor: 'frequency', keyedBy: 'id' }),
    '/api/v1/history?range=1h&screen=plant&sensor=frequency&keyed_by=id',
  )
})

// The CSV button left the key unescaped and did not say which view it was exporting.
test('the CSV link asks for the tag, range and aggregation the chart shows', () => {
  assert.equal(
    csvExportUrl({ range: '6h', sensor: 'Plant E2E:T&P', device: '3', detail: 'auto', agg: 'minmax' }),
    '/api/v1/export/csv?sensor=Plant+E2E%3AT%26P&range=6h&device=3&agg=minmax',
  )
  assert.equal(
    csvExportUrl({ range: '24h', sensor: 'a', detail: 'full', agg: 'avg' }),
    '/api/v1/export/csv?sensor=a&range=24h&detail=full',
  )
})

test('historyUrl sends points, chartPoints keeps them between 200 and 2000', () => {
  assert.match(historyUrl({ range: '24h', points: 812.4 }), /points=812(&|$)/)
  assert.doesNotMatch(historyUrl({ range: '24h' }), /points=/)
  assert.equal(chartPoints(50), 200)
  assert.equal(chartPoints(1440), 1440)
  assert.equal(chartPoints(7680), 2000)
})
