//! Stream helpers: the `Stream` trait, `StreamExt`, `FuturesUnordered`, `iter`, `unfold` and a few more.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

/// A series of values produced asynchronously, the same shape as `futures_core::Stream`.
pub trait Stream {
    type Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>>;
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, None)
    }
}

impl<S: Stream + Unpin + ?Sized> Stream for &mut S {
    type Item = S::Item;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        Pin::new(&mut **self).poll_next(cx)
    }
}

impl<S: Stream + ?Sized> Stream for Box<S>
where
    Box<S>: Unpin,
    S: Unpin,
{
    type Item = S::Item;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        Pin::new(&mut **self).poll_next(cx)
    }
}

impl<P> Stream for Pin<P>
where
    P: std::ops::DerefMut + Unpin,
    P::Target: Stream,
{
    type Item = <P::Target as Stream>::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().as_mut().poll_next(cx)
    }
}

pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;
pub type LocalBoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + 'a>>;

/// A stream over an iterator's items.
pub struct Iter<I> {
    iter: I,
}

impl<I> Unpin for Iter<I> {}

pub fn iter<I: IntoIterator>(i: I) -> Iter<I::IntoIter> {
    Iter { iter: i.into_iter() }
}

impl<I: Iterator> Stream for Iter<I> {
    type Item = I::Item;
    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<I::Item>> {
        Poll::Ready(self.get_mut().iter.next())
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

pub fn empty<T>() -> Iter<std::iter::Empty<T>> {
    iter(std::iter::empty())
}

pub fn once<F: Future>(f: F) -> Once<F> {
    Once { fut: Some(Box::pin(f)) }
}

/// A stream of one future's output.
pub struct Once<F> {
    fut: Option<Pin<Box<F>>>,
}

impl<F> Unpin for Once<F> {}

impl<F: Future> Stream for Once<F> {
    type Item = F::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        let this = self.get_mut();
        let Some(fut) = &mut this.fut else { return Poll::Ready(None) };
        match fut.as_mut().poll(cx) {
            Poll::Ready(v) => {
                this.fut = None;
                Poll::Ready(Some(v))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A stream built by repeatedly running `f` on a state.
pub struct Unfold<T, F, Fut> {
    state: Option<T>,
    f: F,
    fut: Pin<Box<Option<Fut>>>,
}

impl<T, F, Fut> Unpin for Unfold<T, F, Fut> {}

pub fn unfold<T, F, Fut, Item>(init: T, f: F) -> Unfold<T, F, Fut>
where
    F: FnMut(T) -> Fut,
    Fut: Future<Output = Option<(Item, T)>>,
{
    Unfold { state: Some(init), f, fut: Box::pin(None) }
}

impl<T, F, Fut, Item> Stream for Unfold<T, F, Fut>
where
    F: FnMut(T) -> Fut,
    Fut: Future<Output = Option<(Item, T)>>,
{
    type Item = Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Item>> {
        let this = self.get_mut();
        if this.fut.is_none() {
            let Some(state) = this.state.take() else { return Poll::Ready(None) };
            this.fut.set(Some((this.f)(state)));
        }
        let Some(fut) = this.fut.as_mut().as_pin_mut() else { return Poll::Ready(None) };
        match fut.poll(cx) {
            Poll::Ready(step) => {
                this.fut.set(None);
                Poll::Ready(step.map(|(item, next)| {
                    this.state = Some(next);
                    item
                }))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A set of futures that yields each output as soon as it is ready, in completion order.
pub struct FuturesUnordered<F> {
    futures: Vec<Pin<Box<F>>>,
    /// Where the next poll round starts, so one busy future cannot starve the rest.
    next: usize,
}

impl<F> Unpin for FuturesUnordered<F> {}

impl<F> Default for FuturesUnordered<F> {
    fn default() -> Self {
        FuturesUnordered { futures: Vec::new(), next: 0 }
    }
}

impl<F> FuturesUnordered<F> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, fut: F) {
        self.futures.push(Box::pin(fut));
    }

    pub fn len(&self) -> usize {
        self.futures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.futures.is_empty()
    }

    pub fn clear(&mut self) {
        self.futures.clear();
    }
}

impl<F: Future> FromIterator<F> for FuturesUnordered<F> {
    fn from_iter<I: IntoIterator<Item = F>>(iter: I) -> Self {
        FuturesUnordered { futures: iter.into_iter().map(Box::pin).collect(), next: 0 }
    }
}

impl<F: Future> Extend<F> for FuturesUnordered<F> {
    fn extend<I: IntoIterator<Item = F>>(&mut self, iter: I) {
        self.futures.extend(iter.into_iter().map(Box::pin));
    }
}

impl<F: Future> Stream for FuturesUnordered<F> {
    type Item = F::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        let this = self.get_mut();
        let n = this.futures.len();
        if n == 0 {
            return Poll::Ready(None);
        }
        // Current limit: every future is polled on each wake-up, upgrade to per-future wakers if sets grow large.
        for k in 0..n {
            let i = (this.next + k) % n;
            if let Poll::Ready(v) = this.futures[i].as_mut().poll(cx) {
                this.futures.swap_remove(i);
                this.next = if this.futures.is_empty() { 0 } else { i % this.futures.len() };
                return Poll::Ready(Some(v));
            }
        }
        Poll::Pending
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.futures.len(), Some(self.futures.len()))
    }
}

/// A set of futures that yields outputs in the order the futures were pushed.
pub struct FuturesOrdered<F: Future> {
    queue: VecDeque<(Pin<Box<F>>, Option<F::Output>)>,
}

impl<F: Future> Unpin for FuturesOrdered<F> {}

impl<F: Future> Default for FuturesOrdered<F> {
    fn default() -> Self {
        FuturesOrdered { queue: VecDeque::new() }
    }
}

impl<F: Future> FuturesOrdered<F> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_back(&mut self, fut: F) {
        self.queue.push_back((Box::pin(fut), None));
    }

    pub fn push_front(&mut self, fut: F) {
        self.queue.push_front((Box::pin(fut), None));
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

impl<F: Future> FromIterator<F> for FuturesOrdered<F> {
    fn from_iter<I: IntoIterator<Item = F>>(iter: I) -> Self {
        FuturesOrdered { queue: iter.into_iter().map(|f| (Box::pin(f), None)).collect() }
    }
}

impl<F: Future> Stream for FuturesOrdered<F> {
    type Item = F::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        let this = self.get_mut();
        if this.queue.is_empty() {
            return Poll::Ready(None);
        }
        for (fut, out) in this.queue.iter_mut() {
            if out.is_none()
                && let Poll::Ready(v) = fut.as_mut().poll(cx)
            {
                *out = Some(v);
            }
        }
        if this.queue.front().is_some_and(|(_, out)| out.is_some()) {
            return Poll::Ready(this.queue.pop_front().and_then(|(_, out)| out));
        }
        Poll::Pending
    }
}

/// Future returned by `StreamExt::next`.
pub struct Next<'a, S: ?Sized> {
    stream: &'a mut S,
}

impl<S: ?Sized> Unpin for Next<'_, S> {}

impl<S: Stream + Unpin + ?Sized> Future for Next<'_, S> {
    type Output = Option<S::Item>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        Pin::new(&mut *self.get_mut().stream).poll_next(cx)
    }
}

/// Future returned by `StreamExt::collect`.
pub struct Collect<S, C> {
    stream: Pin<Box<S>>,
    out: Option<C>,
}

impl<S, C> Unpin for Collect<S, C> {}

impl<S: Stream, C: Default + Extend<S::Item>> Future for Collect<S, C> {
    type Output = C;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<C> {
        let this = self.get_mut();
        loop {
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => this.out.get_or_insert_with(C::default).extend(Some(item)),
                Poll::Ready(None) => return Poll::Ready(this.out.take().unwrap_or_default()),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// Future returned by `StreamExt::fold`.
pub struct Fold<S, F, Fut, T> {
    stream: Pin<Box<S>>,
    f: F,
    acc: Option<T>,
    fut: Pin<Box<Option<Fut>>>,
}

impl<S, F, Fut, T> Unpin for Fold<S, F, Fut, T> {}

impl<S: Stream, F: FnMut(T, S::Item) -> Fut, Fut: Future<Output = T>, T> Future for Fold<S, F, Fut, T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let this = self.get_mut();
        loop {
            if let Some(fut) = this.fut.as_mut().as_pin_mut() {
                match fut.poll(cx) {
                    Poll::Ready(acc) => {
                        this.acc = Some(acc);
                        this.fut.set(None);
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => {
                    let acc = this.acc.take().expect("Fold polled after completion");
                    this.fut.set(Some((this.f)(acc, item)));
                }
                Poll::Ready(None) => return Poll::Ready(this.acc.take().expect("Fold polled after completion")),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// Future returned by `StreamExt::for_each`.
pub struct ForEach<S, F, Fut> {
    stream: Pin<Box<S>>,
    f: F,
    fut: Pin<Box<Option<Fut>>>,
}

impl<S, F, Fut> Unpin for ForEach<S, F, Fut> {}

impl<S: Stream, F: FnMut(S::Item) -> Fut, Fut: Future<Output = ()>> Future for ForEach<S, F, Fut> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        loop {
            if let Some(fut) = this.fut.as_mut().as_pin_mut() {
                match fut.poll(cx) {
                    Poll::Ready(()) => this.fut.set(None),
                    Poll::Pending => return Poll::Pending,
                }
            }
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => this.fut.set(Some((this.f)(item))),
                Poll::Ready(None) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

pub struct Map<S, F> {
    stream: Pin<Box<S>>,
    f: F,
}

impl<S, F> Unpin for Map<S, F> {}

impl<S: Stream, F: FnMut(S::Item) -> T, T> Stream for Map<S, F> {
    type Item = T;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let this = self.get_mut();
        this.stream.as_mut().poll_next(cx).map(|o| o.map(&mut this.f))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

pub struct Then<S, F, Fut> {
    stream: Pin<Box<S>>,
    f: F,
    fut: Pin<Box<Option<Fut>>>,
}

impl<S, F, Fut> Unpin for Then<S, F, Fut> {}

impl<S: Stream, F: FnMut(S::Item) -> Fut, Fut: Future> Stream for Then<S, F, Fut> {
    type Item = Fut::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Fut::Output>> {
        let this = self.get_mut();
        if this.fut.is_none() {
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => this.fut.set(Some((this.f)(item))),
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
        let Some(fut) = this.fut.as_mut().as_pin_mut() else { return Poll::Ready(None) };
        match fut.poll(cx) {
            Poll::Ready(v) => {
                this.fut.set(None);
                Poll::Ready(Some(v))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

pub struct Filter<S, F, Fut, I> {
    stream: Pin<Box<S>>,
    f: F,
    item: Option<I>,
    fut: Pin<Box<Option<Fut>>>,
}

impl<S, F, Fut, I> Unpin for Filter<S, F, Fut, I> {}

impl<S: Stream, F: FnMut(&S::Item) -> Fut, Fut: Future<Output = bool>> Stream for Filter<S, F, Fut, S::Item> {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(fut) = this.fut.as_mut().as_pin_mut() {
                let keep = match fut.poll(cx) {
                    Poll::Ready(k) => k,
                    Poll::Pending => return Poll::Pending,
                };
                this.fut.set(None);
                if let Some(item) = this.item.take()
                    && keep
                {
                    return Poll::Ready(Some(item));
                }
            }
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => {
                    this.fut.set(Some((this.f)(&item)));
                    this.item = Some(item);
                }
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

pub struct FilterMap<S, F, Fut> {
    stream: Pin<Box<S>>,
    f: F,
    fut: Pin<Box<Option<Fut>>>,
}

impl<S, F, Fut> Unpin for FilterMap<S, F, Fut> {}

impl<S: Stream, F: FnMut(S::Item) -> Fut, Fut: Future<Output = Option<T>>, T> Stream for FilterMap<S, F, Fut> {
    type Item = T;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let this = self.get_mut();
        loop {
            if let Some(fut) = this.fut.as_mut().as_pin_mut() {
                match fut.poll(cx) {
                    Poll::Ready(v) => {
                        this.fut.set(None);
                        if v.is_some() {
                            return Poll::Ready(v);
                        }
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(item)) => this.fut.set(Some((this.f)(item))),
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

pub struct Take<S> {
    stream: Pin<Box<S>>,
    left: usize,
}

impl<S> Unpin for Take<S> {}

impl<S: Stream> Stream for Take<S> {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.get_mut();
        if this.left == 0 {
            return Poll::Ready(None);
        }
        let r = this.stream.as_mut().poll_next(cx);
        if let Poll::Ready(Some(_)) = r {
            this.left -= 1;
        }
        r
    }
}

pub struct Skip<S> {
    stream: Pin<Box<S>>,
    left: usize,
}

impl<S> Unpin for Skip<S> {}

impl<S: Stream> Stream for Skip<S> {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.get_mut();
        loop {
            match this.stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(_)) if this.left > 0 => this.left -= 1,
                other => return other,
            }
        }
    }
}

pub struct Enumerate<S> {
    stream: Pin<Box<S>>,
    count: usize,
}

impl<S> Unpin for Enumerate<S> {}

impl<S: Stream> Stream for Enumerate<S> {
    type Item = (usize, S::Item);
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<(usize, S::Item)>> {
        let this = self.get_mut();
        match this.stream.as_mut().poll_next(cx) {
            Poll::Ready(Some(item)) => {
                this.count += 1;
                Poll::Ready(Some((this.count - 1, item)))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

pub struct Chain<A, B> {
    first: Option<Pin<Box<A>>>,
    second: Pin<Box<B>>,
}

impl<A, B> Unpin for Chain<A, B> {}

impl<A: Stream, B: Stream<Item = A::Item>> Stream for Chain<A, B> {
    type Item = A::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<A::Item>> {
        let this = self.get_mut();
        if let Some(first) = &mut this.first {
            match first.as_mut().poll_next(cx) {
                Poll::Ready(None) => this.first = None,
                other => return other,
            }
        }
        this.second.as_mut().poll_next(cx)
    }
}

/// Ends for good after the inner stream first ends.
pub struct Fuse<S> {
    stream: Option<Pin<Box<S>>>,
}

impl<S> Unpin for Fuse<S> {}

impl<S> Fuse<S> {
    pub fn is_done(&self) -> bool {
        self.stream.is_none()
    }
}

impl<S: Stream> Stream for Fuse<S> {
    type Item = S::Item;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        let this = self.get_mut();
        let Some(stream) = &mut this.stream else { return Poll::Ready(None) };
        let r = stream.as_mut().poll_next(cx);
        if let Poll::Ready(None) = r {
            this.stream = None;
        }
        r
    }
}

/// Runs up to `limit` futures from the stream at once and yields their outputs in stream order.
pub struct Buffered<S: Stream>
where
    S::Item: Future,
{
    stream: Option<Pin<Box<S>>>,
    queue: VecDeque<(Pin<Box<S::Item>>, Option<<S::Item as Future>::Output>)>,
    limit: usize,
}

impl<S: Stream> Unpin for Buffered<S> where S::Item: Future {}

impl<S: Stream> Stream for Buffered<S>
where
    S::Item: Future,
{
    type Item = <S::Item as Future>::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        while this.queue.len() < this.limit {
            let Some(stream) = &mut this.stream else { break };
            match stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(fut)) => this.queue.push_back((Box::pin(fut), None)),
                Poll::Ready(None) => this.stream = None,
                Poll::Pending => break,
            }
        }
        for (fut, out) in this.queue.iter_mut() {
            if out.is_none()
                && let Poll::Ready(v) = fut.as_mut().poll(cx)
            {
                *out = Some(v);
            }
        }
        if this.queue.front().is_some_and(|(_, out)| out.is_some()) {
            return Poll::Ready(this.queue.pop_front().and_then(|(_, out)| out));
        }
        if this.queue.is_empty() && this.stream.is_none() { Poll::Ready(None) } else { Poll::Pending }
    }
}

/// Runs up to `limit` futures from the stream at once and yields outputs as they finish.
pub struct BufferUnordered<S: Stream>
where
    S::Item: Future,
{
    stream: Option<Pin<Box<S>>>,
    running: FuturesUnordered<S::Item>,
    limit: usize,
}

impl<S: Stream> Unpin for BufferUnordered<S> where S::Item: Future {}

impl<S: Stream> Stream for BufferUnordered<S>
where
    S::Item: Future,
{
    type Item = <S::Item as Future>::Output;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        while this.running.len() < this.limit {
            let Some(stream) = &mut this.stream else { break };
            match stream.as_mut().poll_next(cx) {
                Poll::Ready(Some(fut)) => this.running.push(fut),
                Poll::Ready(None) => this.stream = None,
                Poll::Pending => break,
            }
        }
        match Pin::new(&mut this.running).poll_next(cx) {
            Poll::Ready(Some(v)) => Poll::Ready(Some(v)),
            Poll::Ready(None) if this.stream.is_none() => Poll::Ready(None),
            _ => Poll::Pending,
        }
    }
}

pub trait StreamExt: Stream {
    fn next(&mut self) -> Next<'_, Self>
    where
        Self: Unpin,
    {
        Next { stream: self }
    }

    fn poll_next_unpin(&mut self, cx: &mut Context<'_>) -> Poll<Option<Self::Item>>
    where
        Self: Unpin,
    {
        Pin::new(self).poll_next(cx)
    }

    fn collect<C: Default + Extend<Self::Item>>(self) -> Collect<Self, C>
    where
        Self: Sized,
    {
        Collect { stream: Box::pin(self), out: None }
    }

    fn fold<T, F, Fut>(self, init: T, f: F) -> Fold<Self, F, Fut, T>
    where
        Self: Sized,
        F: FnMut(T, Self::Item) -> Fut,
        Fut: Future<Output = T>,
    {
        Fold { stream: Box::pin(self), f, acc: Some(init), fut: Box::pin(None) }
    }

    fn for_each<F, Fut>(self, f: F) -> ForEach<Self, F, Fut>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Fut,
        Fut: Future<Output = ()>,
    {
        ForEach { stream: Box::pin(self), f, fut: Box::pin(None) }
    }

    fn map<T, F: FnMut(Self::Item) -> T>(self, f: F) -> Map<Self, F>
    where
        Self: Sized,
    {
        Map { stream: Box::pin(self), f }
    }

    fn then<F, Fut>(self, f: F) -> Then<Self, F, Fut>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Fut,
        Fut: Future,
    {
        Then { stream: Box::pin(self), f, fut: Box::pin(None) }
    }

    fn filter<F, Fut>(self, f: F) -> Filter<Self, F, Fut, Self::Item>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> Fut,
        Fut: Future<Output = bool>,
    {
        Filter { stream: Box::pin(self), f, item: None, fut: Box::pin(None) }
    }

    fn filter_map<F, Fut, T>(self, f: F) -> FilterMap<Self, F, Fut>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Fut,
        Fut: Future<Output = Option<T>>,
    {
        FilterMap { stream: Box::pin(self), f, fut: Box::pin(None) }
    }

    fn take(self, n: usize) -> Take<Self>
    where
        Self: Sized,
    {
        Take { stream: Box::pin(self), left: n }
    }

    fn skip(self, n: usize) -> Skip<Self>
    where
        Self: Sized,
    {
        Skip { stream: Box::pin(self), left: n }
    }

    fn enumerate(self) -> Enumerate<Self>
    where
        Self: Sized,
    {
        Enumerate { stream: Box::pin(self), count: 0 }
    }

    fn chain<B: Stream<Item = Self::Item>>(self, other: B) -> Chain<Self, B>
    where
        Self: Sized,
    {
        Chain { first: Some(Box::pin(self)), second: Box::pin(other) }
    }

    fn fuse(self) -> Fuse<Self>
    where
        Self: Sized,
    {
        Fuse { stream: Some(Box::pin(self)) }
    }

    fn buffered(self, n: usize) -> Buffered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        Buffered { stream: Some(Box::pin(self)), queue: VecDeque::new(), limit: n.max(1) }
    }

    fn buffer_unordered(self, n: usize) -> BufferUnordered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        BufferUnordered { stream: Some(Box::pin(self)), running: FuturesUnordered::new(), limit: n.max(1) }
    }

    fn boxed<'a>(self) -> BoxStream<'a, Self::Item>
    where
        Self: Sized + Send + 'a,
    {
        Box::pin(self)
    }

    fn boxed_local<'a>(self) -> LocalBoxStream<'a, Self::Item>
    where
        Self: Sized + 'a,
    {
        Box::pin(self)
    }
}

impl<S: Stream + ?Sized> StreamExt for S {}
