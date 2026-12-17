import React from 'react';
import {Composition, Img, registerRoot, useCurrentFrame} from 'remotion';
import type {Request} from './request.ts';
import {Overlay} from './templates.tsx';

const Picture = (props: {src: string; style: React.CSSProperties}) => <Img {...props}/>;
const Frame = (props: Request) => <Overlay request={props} frame={useCurrentFrame()} Picture={Picture} />;
const defaults: Request = {
  composition: 'Progress', color: 'amber', width: 720, height: 1280, fps: 30, frames: 1,
};

registerRoot(() => (
  <Composition
    id="Overlay"
    component={Frame}
    defaultProps={defaults}
    calculateMetadata={({props}) => ({
      width: props.width, height: props.height, fps: props.fps, durationInFrames: props.frames,
    })}
  />
));
