/** One writer lease per factory. A second holder is refused. */
export class Lease {
  constructor() {
    this.holder = null;
    this.epoch = 0;
  }

  claim(host) {
    if (this.holder && this.holder !== host) {
      return {ok: false, holder: this.holder, epoch: this.epoch};
    }
    if (this.holder !== host) this.epoch += 1;
    this.holder = host;
    return {ok: true, holder: this.holder, epoch: this.epoch};
  }

  release(host) {
    if (this.holder !== host) return {ok: false, holder: this.holder, epoch: this.epoch};
    this.holder = null;
    return {ok: true, holder: null, epoch: this.epoch};
  }
}
