using System.Diagnostics;

namespace EjoyFramework.Online;

/// <summary>Bounded rolling latency sample. No player identifiers or request bodies.</summary>
internal sealed class RequestMetrics
{
    private readonly double[] m_Samples = new double[2048];
    private long m_Total;
    private long m_Failures;

    public async Task Measure(HttpContext context, RequestDelegate next)
    {
        long started = Stopwatch.GetTimestamp();
        bool failed = true;
        try
        {
            await next(context);
            failed = context.Response.StatusCode >= 400;
        }
        finally
        {
            lock (m_Samples)
            {
                m_Samples[m_Total++ % m_Samples.Length] = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
                if (failed) m_Failures++;
            }
        }
    }

    public object Snapshot()
    {
        lock (m_Samples)
        {
            var sample = m_Samples[..(int)Math.Min(m_Total, m_Samples.Length)];
            Array.Sort(sample);
            double Percentile(double p) => sample.Length == 0 ? 0 : sample[(int)((sample.Length - 1) * p)];
            return new { total = m_Total, failures = m_Failures, p50Ms = Percentile(.5),
                p95Ms = Percentile(.95), p99Ms = Percentile(.99) };
        }
    }
}
