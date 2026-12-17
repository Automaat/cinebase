import React from 'react';
import {Composition, registerRoot, useCurrentFrame} from 'remotion';
import type {Request} from './request.ts';
import {Overlay} from './templates.tsx';

const Frame = (props: Request) => <Overlay request={props} frame={useCurrentFrame()} />;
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
