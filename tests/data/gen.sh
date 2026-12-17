#!/bin/sh
# Regenerate test raws and ngspice reference measurement logs.
set -e
cd "$(dirname "$0")"
rm -f *.raw *.log
for f in rc_step rlc_ac opamp_ac dc_nested desc_dc ring_step peak_lp thd; do
  ngspice -b -r $f.raw $f.cir > /dev/null 2>&1
  ngspice -b $f.cir > $f.log 2>&1  # .meas only runs without -r
done
ngspice -b multi.cir > multi.log 2>&1
ngspice -b ascii.cir > ascii.log 2>&1
