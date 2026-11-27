// Keep Cargo flags ahead of any arguments forwarded to rustc or libtest.
module.exports = function cargoTimings(args, env = process.env) {
  return env.KIKI_CARGO_TIMINGS === "1"
    ? [args[0], "--timings", ...args.slice(1)]
    : args;
};
